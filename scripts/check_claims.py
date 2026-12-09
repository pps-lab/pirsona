#!/usr/bin/env python3
"""Check the numbers the paper states against the results in this repository.

Every claim below names where the paper states it, the file its value is read from, and what
the value must be. With no options the check is strict: a value has to round to the paper's
number at the paper's precision, and a bound has to hold as stated. That is the right check
for the result files that are checked in, and for anything that does not depend on the machine
(message sizes, proof sizes, derived quantities).

After re-running benchmarks on other hardware, timings will differ. `--tolerance 0.25` accepts
a timing within 25% of the paper's value (and a bound exceeded by at most 25%); sizes and counts
stay strict.

    python3 scripts/check_claims.py                    # strict, on the files as they are
    python3 scripts/check_claims.py --tolerance 0.25   # after a re-run on a comparable machine
    python3 scripts/check_claims.py --only e2e,vega    # some groups
    python3 scripts/check_claims.py --heights 20 22    # only claims about these tree heights
    python3 scripts/check_claims.py --markdown         # the claims table of CLAIMS.md

A claim whose data is absent is PENDING, not failed (a reduced run has no height 28; two
rescaling cells await a re-run). `--require-all` turns PENDING into a failure.
Exit status: 0 if nothing failed, 1 otherwise.
"""

from __future__ import annotations

import argparse
import csv
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "scripts" / "plots" / "data"
sys.path.insert(0, str(ROOT / "scripts" / "plots"))

# Constants the paper takes from elsewhere.
INTERACTION_S = 10.6      # Whalen et al., mean WebAuthn ceremony with an external authenticator
CAPTCHA_S = 24.5          # Whalen et al., mean hCaptcha solving time
SERVER_USD_PER_HOUR = 18  # c8i.96xlarge, on demand
LINK_MBIT, LINK_RTT_S, ROUND_TRIPS = 80, 0.050, 3


class Missing(Exception):
    """The data a claim needs is not there."""


# ---- data access ------------------------------------------------------------------------

_cache: dict = {}


def table(name: str, key: str = "h") -> dict:
    """{key value: row} of a CSV in scripts/plots/data."""
    if name not in _cache:
        path = DATA / name
        if not path.is_file():
            raise Missing(f"{name} not generated")
        with path.open(newline="") as f:
            _cache[name] = list(csv.DictReader(f))
    rows = _cache[name]
    if key == "e2e":
        # (device, height, profile, transport); e2e(profile, transport) is the laptop at height 20.
        return {(r["device"], int(r["height"]), r["profile"], r["transport"]): r for r in rows}
    return {int(r[key]): r for r in rows}


def cell(name: str, h, column: str, key: str = "h") -> float:
    rows = table(name, key)
    if h not in rows:
        raise Missing(f"{name} has no row for {h}")
    value = rows[h].get(column, "")
    if value == "":
        raise Missing(f"{name}: {column} at {h} not measured")
    return float(value)


def lat(h, col): return cell("system-latency.csv", h, col)
def net(h, col): return cell("system-network.csv", h, col)
def link(h, col): return cell("system-latency-link.csv", h, col)
def zk(h, col): return cell("zk-results.csv", h, col)
def db(h, col): return cell("database-maintenance.csv", h, col)
def zcash(h, col): return cell("zcash-insertion.csv", h, col)
def e2e(profile, transport, col, device="laptop-chrome", h=20): return cell("e2e-latency.csv", (device, h, profile, transport), col, key="e2e")


def series(fn, col, heights=(20, 22, 24, 26, 28)) -> list[float]:
    return [fn(h, col) for h in heights]


def setup_ms(device: str, h: int = 20) -> float:
    """Vega proving-key derivation on a client device, from the recorded browser runs."""
    import gen_plot_data as g

    for file in sorted((ROOT / "results").glob("*prove_results*")):
        for run in g.parse_runs(file):
            if run.get("prover") == "vega" and g.device_of(run) == device and int(run.get("merklePathLength", 0)) == h and "setupMs" in run:
                return float(run["setupMs"])
    raise Missing(f"no Vega run with setupMs for {device} at height {h}")


def network_seconds(h: int = 28) -> float:
    return net(h, "total") * 8 / LINK_MBIT + ROUND_TRIPS * LINK_RTT_S


def total_with_interaction(h: int = 28) -> float:
    return INTERACTION_S + lat(h, "total") + network_seconds(h)


def link_with_interaction(h: int = 28) -> float:
    """Latency figure on the constrained link: start of the interaction to the verified proof,
    with the parameter generation and upload overlapping the interaction."""
    prepare = link(h, "pubparams") + link(h, "upload")
    return max(INTERACTION_S, prepare) + link(h, "total") - prepare


def link_model_error() -> float:
    """Largest relative difference, at 2^20, between the link model of the latency figure on the
    constrained link and the transfers measured through the relay: the parameter upload, and the
    two PIR requests without the server's compute time (Server-Timing)."""
    import json
    import statistics

    path = ROOT / "e2e" / "results" / "rebuttal-relay.json"
    if not path.is_file():
        raise Missing("e2e/results/rebuttal-relay.json not recorded")
    runs = json.loads(path.read_text())["runs"]

    def measured(route: str) -> float:
        xs = [q["totalMs"] - q.get("serverMs", 0) for r in runs if r.get("ok") for q in r["requests"] if q["path"] == route]
        if not xs:
            raise Missing(f"no {route} requests in {path.name}")
        return statistics.median(xs) / 1000

    pairs = (("/v1/pir/params", link(20, "upload")), ("/v1/pir/lookup", link(20, "net_kpir")), ("/v1/pir/path", link(20, "net_treepir")))
    return max(abs(model - measured(route)) / measured(route) for route, model in pairs)


# ---- expectations -----------------------------------------------------------------------

def eq(expected: float, quantum: float):
    """The value, rounded to the paper's precision (`quantum`), equals `expected`."""
    return ("eq", expected, quantum)


def le(bound: float): return ("le", bound, None)
def ge(bound: float): return ("ge", bound, None)
def approx(expected: float, rel: float): return ("approx", expected, rel)
def true(): return ("true", True, None)


def describe(expect) -> str:
    kind, value, extra = expect
    if kind == "eq":
        decimals = max(0, -int(f"{extra:e}".split("e")[1]))
        return f"{value:.{decimals}f}"
    if kind == "le":
        return f"≤ {value:g}"
    if kind == "ge":
        return f"≥ {value:g}"
    if kind == "approx":
        return f"{value:g} ± {extra:.0%}"
    return "holds"


def judge(expect, value, timing: bool, tolerance: float) -> bool:
    kind, target, extra = expect
    loose = timing and tolerance > 0
    if kind == "true":
        return bool(value)
    if kind == "eq":
        if loose:
            return abs(value - target) <= tolerance * abs(target)
        return abs(round(value / extra) * extra - target) < extra / 1e6
    if kind == "le":
        return value <= target * (1 + tolerance if loose else 1)
    if kind == "ge":
        return value >= target * (1 - tolerance if loose else 1)
    if kind == "approx":
        return abs(value - target) <= max(extra, tolerance if loose else 0) * abs(target)
    raise ValueError(kind)


# ---- the claims -------------------------------------------------------------------------
# (id, group, heights, timing?, where in the paper, statement, unit, value function, expectation)
#
# group names the run_all.sh part that produces the data:
#   pir       full protocol and database benchmarks on the server
#   zcash     the Zcash baseline
#   vega      native Vega verification and proof size
#   device    browser proving on the client devices (recorded, not re-measured by run_all.sh)
#   e2e       end-to-end deployment on one machine
#   derived   arithmetic on the above and on constants from the literature

CLAIMS = []


def claim(id_, group, heights, timing, where, text, unit, fn, expect):
    CLAIMS.append(dict(id=id_, group=group, heights=tuple(heights), timing=timing, where=where, text=text, unit=unit, fn=fn, expect=expect))


# End-to-end latency of the protocol's computation (Figure "system latency").
for h, s in ((20, 1.0), (22, 1.1), (24, 1.5), (26, 2.4), (28, 4.2)):
    claim(f"L-{h}", "pir", [h], True, "§Evaluation, End-to-End Latency; latency figure",
          f"Latency of a presence check at 2^{h} credentials", "s", lambda h=h: lat(h, "total"), eq(s, 0.1))
claim("L-below-2s", "pir", [20, 22, 24], True, "§Evaluation, End-to-End Latency",
      "Latency stays below two seconds up to 2^24 credentials", "s", lambda: max(series(lat, "total", (20, 22, 24))), le(2.0))
claim("L-sig-hidden", "pir", [22, 24, 26, 28], False, "§Evaluation, End-to-End Latency",
      "From 2^22 on, the signature proof finishes before the Merkle-path PIR", "",
      lambda: all(lat(h, "treepir") >= lat(h, "sig_proof") for h in (22, 24, 26, 28)), true())

# End-to-end latency on a constrained link (Figure "system latency, link"): server PIR, proofs on
# the iPhone, and every request through the Oblivious HTTP relay on 10 Mbit/s with 100 ms round trips.
for h, s in ((20, 7.5), (22, 8.6), (24, 9.2), (26, 10.6), (28, 12.6)):
    claim(f"K-{h}", "pir", [h], True, "§Evaluation, End-to-End Latency; latency figure on the link",
          f"Latency at 2^{h} credentials on 10 Mbit/s, 100 ms, Oblivious HTTP, iPhone proofs", "s", lambda h=h: link(h, "total"), eq(s, 0.1))
claim("K-sig-hidden", "pir", [20, 22, 24, 26, 28], False, "§Evaluation, End-to-End Latency; latency figure on the link",
      "The phone's signature proof finishes before the Merkle-path PIR round", "",
      lambda: all(link(h, "treepir") + link(h, "net_treepir") >= link(h, "sig_proof") for h in (20, 22, 24, 26, 28)), true())
claim("K-link-model", "derived", [20], True, "§Evaluation, End-to-End Latency; latency figure on the link",
      "Link model (bytes over the link plus one round trip) against the transfers measured through the relay at 2^20", "%",
      lambda: 100 * link_model_error(), le(5))
claim("K-with-interaction-20", "derived", [20], True, "§Evaluation, End-to-End Latency; interaction timeline",
      f"On the link, interaction ({INTERACTION_S} s) overlapping the parameter upload, then the check, at 2^20", "s",
      lambda: link_with_interaction(20), eq(12.3, 0.1))
claim("K-with-interaction", "derived", [28], True, "§Evaluation, End-to-End Latency",
      f"On the link, interaction ({INTERACTION_S} s) overlapping the parameter upload, then the check, at 2^28", "s",
      lambda: link_with_interaction(28), eq(16.2, 0.1))
claim("K-vs-captcha", "derived", [28], True, "§Evaluation, End-to-End Latency",
      f"On the link, faster than an hCaptcha ({CAPTCHA_S} s) at 2^28", "%", lambda: 100 * (1 - link_with_interaction(28) / CAPTCHA_S), eq(34, 1))

# Communication (Table "network costs").
for h, params, total in ((20, 6.8, 7.7), (22, 7.8, 8.7), (24, 7.9, 8.9), (26, 8.1, 9.6), (28, 8.3, 9.9)):
    claim(f"N-params-{h}", "pir", [h], False, "Table: network costs", f"Spiral public parameters at 2^{h}", "MB",
          lambda h=h: net(h, "pubparams"), eq(params, 0.1))
    claim(f"N-total-{h}", "pir", [h], False, "Table: network costs", f"Total communication at 2^{h}", "MB",
          lambda h=h: net(h, "total"), eq(total, 0.1))
claim("N-rest-28", "pir", [28], False, "§Evaluation, Communication Cost",
      "PIR exchanges and proofs together stay below 1.6 MB at 2^28", "MB", lambda: net(28, "total") - net(28, "pubparams"), le(1.6))

# Database maintenance (Table "db maintenance", Zcash insertion figure, abstract).
for h, ms in ((20, 2.0), (22, 2.2), (24, 2.6), (26, 2.8), (28, 3.1)):
    claim(f"D-insert-{h}", "pir", [h], True, "Table: database maintenance" + ("; abstract" if h == 28 else ""),
          f"Credential insertion at 2^{h}", "ms", lambda h=h: db(h, "insertion_ms"), eq(ms, 0.1))
for h, ms, q in ((20, 3.3, 0.1), (22, 3.6, 0.1), (24, 3.8, 0.1), (26, 4.2, 0.1), (28, 13, 1)):
    claim(f"D-remove-{h}", "pir", [h], True, "Table: database maintenance", f"Credential removal at 2^{h}", "ms",
          lambda h=h: db(h, "removal_ms"), eq(ms, q))
for h, s, q in ((20, 2.8, 0.1), (22, 12, 1), (24, 59, 1), (26, 390, 10), (28, 1800, 100)):
    claim(f"D-rescale-{h}", "pir", [h], True, "Table: database maintenance", f"Rescaling to 2^{h}", "s",
          lambda h=h: db(h, "rescaling_s"), eq(s, q))
claim("Z-rebuild-19", "zcash", [19], True, "§Evaluation, Database Updates", "Zcash construction: one insertion at 2^19", "s",
      lambda: zcash(19, "zcash_rebuild") / 1000, eq(7.5, 0.1))
claim("Z-rebuild-26", "zcash", [26], True, "§Evaluation, Database Updates", "Zcash construction: one insertion at 2^26", "min",
      lambda: zcash(26, "zcash_rebuild") / 60000, eq(3, 1))

# Zero-knowledge proofs (Table "zk").
claim("P-acc-laptop-min", "device", [20], True, "§Evaluation, Proof Generation", "Accumulator proof, laptop, smallest tree", "ms",
      lambda: zk(20, "m5-vega_acc_proof_ms"), eq(127, 1))
claim("P-acc-laptop-max", "device", [28], True, "§Evaluation, Proof Generation", "Accumulator proof, laptop, largest tree", "ms",
      lambda: zk(28, "m5-vega_acc_proof_ms"), eq(140, 1))
claim("P-acc-phone-min", "device", [20], True, "§Evaluation, Proof Generation", "Accumulator proof, phone, smallest tree", "ms",
      lambda: zk(20, "iphone-vega_acc_proof_ms"), eq(215, 1))
claim("P-acc-phone-max", "device", [28], True, "§Evaluation, Proof Generation", "Accumulator proof, phone, largest tree", "ms",
      lambda: zk(28, "iphone-vega_acc_proof_ms"), eq(295, 1))
claim("P-sig-laptop", "device", [20, 22, 24, 26, 28], True, "§Evaluation, Proof Generation",
      "Signature proof, laptop, mean over tree heights (\"approximately 350 ms\")", "ms",
      lambda: sum(series(zk, "m5-vega_sig_proof_ms")) / 5, approx(350, 0.03))
claim("P-sig-phone-min", "device", [20, 22, 24, 26, 28], True, "§Evaluation, Proof Generation", "Signature proof, phone, fastest height", "ms",
      lambda: min(series(zk, "iphone-vega_sig_proof_ms")), eq(530, 10))
claim("P-sig-phone-max", "device", [20, 22, 24, 26, 28], True, "§Evaluation, Proof Generation", "Signature proof, phone, slowest height", "ms",
      lambda: max(series(zk, "iphone-vega_sig_proof_ms")), eq(640, 10))
claim("P-phone-under-1s", "device", [28], True, "§Evaluation, Proof Generation", "Both proofs on the phone at 2^28", "ms",
      lambda: zk(28, "iphone-vega_sig_proof_ms") + zk(28, "iphone-vega_acc_proof_ms"), le(1000))
claim("P-setup-laptop", "device", [20], True, "§Evaluation, Proof Generation", "Proving-key derivation, laptop", "s",
      lambda: setup_ms("m5") / 1000, eq(1.1, 0.1))
claim("P-setup-phone", "device", [20], True, "§Evaluation, Proof Generation", "Proving-key derivation, phone", "s",
      lambda: setup_ms("iphone") / 1000, eq(1.5, 0.1))
claim("P-verify", "vega", [20, 22, 24, 26, 28], True, "§Evaluation, Proof Generation", "Verifying both proofs, slowest height", "ms",
      lambda: max(series(zk, "verify_ms")), le(45))
claim("P-size", "vega", [20, 22, 24, 26, 28], False, "§Evaluation, Proof Generation; Table: zk", "Both proofs together, largest", "KB",
      lambda: max(series(zk, "proof_kb")), eq(154, 1))

# Derived quantities.
claim("X-network", "derived", [28], False, "§Evaluation, End-to-End Latency",
      f"Network time at 2^28 on {LINK_MBIT} Mbit/s with {ROUND_TRIPS} round trips of {LINK_RTT_S * 1000:g} ms", "s",
      lambda: network_seconds(28), eq(1.1, 0.1))
claim("X-under-16s", "derived", [28], True, "§Evaluation, End-to-End Latency",
      f"Interaction ({INTERACTION_S} s) + latency + network at 2^28", "s", lambda: total_with_interaction(28), le(16))
claim("X-vs-captcha", "derived", [28], True, "§Evaluation, End-to-End Latency",
      f"Faster than an hCaptcha ({CAPTCHA_S} s) at 2^28", "%", lambda: 100 * (1 - total_with_interaction(28) / CAPTCHA_S), eq(35, 1))
claim("X-cost-24", "derived", [24], True, "§Evaluation, End-to-End Latency",
      f"Server cost per request at 2^24 (${SERVER_USD_PER_HOUR}/h, one request at a time)", "cent",
      lambda: 100 * SERVER_USD_PER_HOUR / 3600 * lat(24, "total"), le(1))
claim("X-cost-28", "derived", [28], True, "§Evaluation, End-to-End Latency", "Server cost per request at 2^28", "cent",
      lambda: 100 * SERVER_USD_PER_HOUR / 3600 * lat(28, "total"), eq(2, 1))

# End-to-end deployment, tree height 20 (rebuttal; main evaluation of the final version).
for transport in ("direct", "relay"):
    name = "direct" if transport == "direct" else "Oblivious HTTP relay"
    for profile in ("unshaped", "rebuttal"):
        claim(f"E-verified-{profile}-{transport}", "e2e", [20], False, "End-to-end measurement",
              f"All presence checks verify ({profile} link, {name})", "",
              lambda p=profile, t=transport: e2e(p, t, "verified") == e2e(p, t, "runs") > 0, true())
    claim(f"E-upload-{transport}", "e2e", [20], True, "End-to-end measurement; rebuttal",
          f"Parameter upload at 10 Mbit/s, 100 ms ({name})", "s", lambda t=transport: e2e("rebuttal", t, "upload_ms") / 1000, approx(5.5, 0.05))
    claim(f"E-round1-{transport}", "e2e", [20], True, "End-to-end measurement; rebuttal",
          f"Keyword-PIR round at 10 Mbit/s, 100 ms ({name})", "s", lambda t=transport: e2e("rebuttal", t, "round1_ms") / 1000, approx(0.7, 0.1))
    claim(f"E-round2-{transport}", "e2e", [20], True, "End-to-end measurement; rebuttal",
          f"Merkle-path PIR round at 10 Mbit/s, 100 ms ({name})", "s", lambda t=transport: e2e("rebuttal", t, "round2_ms") / 1000, approx(1.1, 0.1))
claim("E-relay-bytes", "e2e", [20], False, "End-to-end measurement; rebuttal", "Oblivious HTTP adds to the bytes sent", "%",
      lambda: 100 * (e2e("unshaped", "relay", "bytes_up") / e2e("unshaped", "direct", "bytes_up") - 1), le(1))
claim("E-relay-latency", "e2e", [20], True, "End-to-end measurement; rebuttal",
      "Oblivious HTTP adds to tap-to-verified, unshaped link, relay on the same machine", "ms",
      lambda: e2e("unshaped", "relay", "tapToVerified_ms") - e2e("unshaped", "direct", "tapToVerified_ms"), le(200))
claim("E-after-interaction", "e2e", [20], True, "End-to-end measurement",
      f"Left after a {INTERACTION_S} s interaction at 10 Mbit/s, 100 ms, through the relay", "s",
      lambda: e2e("rebuttal", "relay", "after_interaction_ms") / 1000, approx(3.5, 0.1))

SOURCES = {
    "pir": "`scripts/plots/data/system-*.csv`, `database-maintenance.csv` ← `results/server/`",
    "zcash": "`scripts/plots/data/zcash-insertion.csv` ← `results/server/m8i-24x-zcash/`",
    "vega": "`scripts/plots/data/zk-results.csv` ← `results/native_vega_results.json`",
    "device": "`scripts/plots/data/zk-results.csv` ← `results/*prove_results*`",
    "e2e": "`scripts/plots/data/e2e-latency.csv` ← `e2e/results/*.json`",
    "derived": "computed from the rows above",
}


HEADER = """# Claims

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

"""


def fmt(value) -> str:
    if isinstance(value, bool):
        return "yes" if value else "no"
    return f"{value:.4g}"


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--tolerance", type=float, default=0.0, help="relative slack for timing claims (default: strict)")
    p.add_argument("--only", default="", help="comma-separated groups: " + ", ".join(SOURCES))
    p.add_argument("--heights", type=int, nargs="+", default=None, help="only claims about these tree heights")
    p.add_argument("--require-all", action="store_true", help="treat a claim with no data as failed")
    p.add_argument("--markdown", action="store_true", help="print the claims as a Markdown table and exit")
    a = p.parse_args()

    groups = [g for g in a.only.split(",") if g]
    unknown = [g for g in groups if g not in SOURCES]
    if unknown:
        p.error(f"unknown group {unknown[0]!r}; groups: {', '.join(SOURCES)}")
    claims = [c for c in CLAIMS if not groups or c["group"] in groups]
    if a.heights:
        claims = [c for c in claims if set(c["heights"]) <= set(a.heights)]

    results = []
    for c in claims:
        try:
            value = c["fn"]()
            status = "PASS" if judge(c["expect"], value, c["timing"], a.tolerance) else "FAIL"
            shown = fmt(value)
        except Missing as reason:
            status, shown = "PENDING", f"({reason})"
        results.append((c, shown, status))

    if a.markdown:
        print(HEADER + "\n".join(f"- `{g}`: {src}" for g, src in SOURCES.items()) + "\n")
        print("| Id | Claim | Where in the paper | Expected | In the artifact | Kind | Part |")
        print("|---|---|---|---|---|---|---|")
        for c, shown, status in results:
            unit = f" {c['unit']}" if c["unit"] else ""
            have = shown + unit if status != "PENDING" else "no data yet"
            print(f"| {c['id']} | {c['text']} | {c['where']} | {describe(c['expect'])}{unit} | {have} | {'timing' if c['timing'] else 'exact'} | {c['group']} |")
        return 0

    width = max(len(c["text"]) for c, _, _ in results) if results else 0
    for c, shown, status in results:
        unit = f" {c['unit']}" if c["unit"] else ""
        print(f"{status:<8}{c['id']:<28}{c['text']:<{width}}  expected {describe(c['expect'])}{unit}, got {shown}{unit if status != 'PENDING' else ''}")
    count = {s: sum(1 for _, _, st in results if st == s) for s in ("PASS", "FAIL", "PENDING")}
    mode = "strict" if a.tolerance == 0 else f"timings within {a.tolerance:.0%}"
    print(f"\n{count['PASS']} passed, {count['FAIL']} failed, {count['PENDING']} pending ({mode})")
    return 1 if count["FAIL"] or (a.require_all and count["PENDING"]) else 0


if __name__ == "__main__":
    sys.exit(main())
