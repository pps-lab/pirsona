#!/usr/bin/env python3
"""Regenerate the CSV data behind the evaluation bar plots.

Source of truth are the LaTeX result tables that
full_protocol_to_latex.py emits (``latency.tex`` and ``network.tex``).  We parse those tables rather
than the raw Criterion JSON so that the figures are numerically identical to
the breakdown tables reported in the paper.

Proof *generation* is a client cost, so when browser prover result files are
available (``--device-results``) the two proving columns are taken from the
device run instead of the server table, keyed by ``merklePathLength``.  Proof
*verification* stays with the server numbers: the relying party verifies, and
the browser prover skips verification entirely.

Usage (from the paper root):

    python3 plots/gen_plot_data.py
    python3 plots/gen_plot_data.py --benchmarks /path/to/benchmarks

Writes ``plots/data/system-latency.csv`` and ``plots/data/system-network.csv``.
"""

from __future__ import annotations

import argparse
import csv
import json
import math
from pathlib import Path
from typing import Optional

PAPER_ROOT = Path(__file__).resolve().parent.parent
ZK_PASSKEYS = PAPER_ROOT.parent
DEFAULT_BENCHMARKS = ZK_PASSKEYS / "scripts"
# Device proving runs (e2e/scripts/proofs.js, and the paper's recordings); a directory is
# scanned for every *prove_results* file.
DEFAULT_DEVICE_RESULTS = ZK_PASSKEYS / "results"
# Zcash nullifier-PIR baseline tables, produced by
# zcash-pir/scripts/zcash_pir_to_latex.py.
DEFAULT_ZCASH_TABLES = ZK_PASSKEYS / "zcash-pir" / "scripts"

# Client-side ZK rows, reported per device: (row label, field key).  The labels
# are abbreviated to keep the table inside a single column; the field keys are
# also CSV column names and FIELD_ALIASES entries, so they must not follow.
ZK_CLIENT_ROWS = (
    ("Sig. witness (ms)", "sig_witness_ms"),
    ("Sig. proof (ms)", "sig_proof_ms"),
    ("Accum. witness (ms)", "acc_witness_ms"),
    ("Accum. proof (ms)", "acc_proof_ms"),
)

# How each device is named in the table, in display order: hardware followed by
# the browser the run was made in.
DEVICE_LABELS = {
    "m5": "Apple M5 Pro (Chrome)",
    "iphone": "iPhone 17 Pro (Safari)",
    "m5-vega": "Vega: Apple M5 Pro (Chrome)",
    "iphone-vega": "Vega: iPhone 17 Pro (Safari)",
}



def device_label(name: str) -> str:
    """A device's name in the tables: the paper's devices by name, others (a run of
    e2e/scripts/proofs.js, named with --device) as given."""
    if name in DEVICE_LABELS:
        return DEVICE_LABELS[name]
    bare = name.removesuffix(VEGA_SUFFIX).replace("_", r"\_")
    return f"Vega: {bare}" if name.endswith(VEGA_SUFFIX) else bare


# Vega (vega/, the pps-lab/vega-passkeys submodule) runs are keyed
# "<device>-vega" and never feed the latency figure.  The browser benchmark proves
# the split pair (signature + accumulator, like Noir's); a run of the combined
# single proof (verena.se's) fills "Combined proof".  Rows
# a device has no value for are left out.
VEGA_SUFFIX = "-vega"
VEGA_CLIENT_ROWS = (
    ("Sig. proof (ms)", "sig_proof_ms"),
    ("Accum. proof (ms)", "acc_proof_ms"),
    ("Combined proof (ms)", "vega_proof_ms"),
)
# Vega verification is the relying party's cost, measured natively in Rust
# (vega/core/examples/bench_split.rs), for the split pair.
DEFAULT_VEGA_NATIVE = ZK_PASSKEYS / "results" / "native_vega_results.json"

# The two proving columns a client-device run contributes to the latency plot.
DEVICE_ROWS = ("sig_proof", "acc_proof")

# Field names differ between the node benchmark and the browser prover.
FIELD_ALIASES = {
    "sig_witness_ms": ("signatureWitnessMs", "signatureWitnessGenerationMs"),
    "sig_proof_ms": ("signatureProofMs", "signatureProofGenerationMs"),
    "acc_witness_ms": ("accumulatorWitnessMs", "accumulatorWitnessGenerationMs"),
    "acc_proof_ms": ("accumulatorProofMs", "accumulatorProofGenerationMs"),
    # A Vega run is either combined-only (proofMs, e.g. the iOS app) or split with
    # the combined form measured alongside (combinedProofMs).
    "vega_proof_ms": ("combinedProofMs", "proofMs"),
}

HEIGHTS = (20, 22, 24, 26, 28)

# The constrained link of the latency figure: 10 Mbit/s in each direction and a 100 ms round
# trip, the link of the end-to-end measurements (e2e/scripts/bench.js --profile constrained).
# Each request costs its bytes over the link plus one round trip; the requests go through the
# Oblivious HTTP relay, whose encapsulation overhead is taken from those measurements.
LINK_MBIT = 10.0
LINK_RTT_S = 0.100
DEFAULT_E2E_RESULTS = ZK_PASSKEYS / "e2e" / "results"
# The device name of the end-to-end series from the laptop's Chrome (make server REMOTE=... E2E=1); any other is a phone's.
E2E_LAPTOP = "laptop-chrome"
# The requests of a presence check whose bytes scale with the tree, by their e2e path.
E2E_PIR_REQUESTS = ("/v1/pir/params", "/v1/pir/lookup", "/v1/pir/path", "/widget/:id/verify/proof")

# (csv column, row label in latency.tex).  Latencies are milliseconds.
LATENCY_ROWS = (
    ("pubparams", "Public Parameter Generation (ms)"),
    ("kpir_query", "KPIR Query (ms)"),
    ("kpir_eval", "KPIR Eval (ms)$^\\dagger$"),
    ("kpir_extract", "KPIR Extract (ms)"),
    ("treepir_query", "TreePIR Query (ms)"),
    ("treepir_eval", "TreePIR Eval (ms)$^\\dagger$"),
    ("treepir_extract", "TreePIR Extract (ms)"),
    ("sig_proof", "ZK Signature Proof (ms)"),
    ("acc_proof", "ZK Accumulator Proof (ms)"),
    ("verify", "ZK Proof Verification (ms)"),
)

# (csv column, row label in network.tex).  Sizes are megabytes.
NETWORK_ROWS = (
    ("pubparams", "Spiral Public Params (MB)"),
    ("kpir_query", "KPIR Query (MB)"),
    ("kpir_response", "KPIR Response (MB)"),
    ("treepir_query", "TreePIR Query (MB)"),
    ("treepir_response", "TreePIR Response (MB)"),
    ("zk_proof", "ZK Proof (MB)"),
)


def parse_table_heights(path: Path) -> tuple[tuple[int, ...], dict[str, list[Optional[float]]]]:
    """Like `parse_table`, but reads the heights out of the table's own header.

    The Zcash baseline sweeps a different set of heights from the system
    tables (it adds the depth-19 configuration the deployment evaluates at), so
    the column count cannot be assumed. Unmeasured cells come back as None
    rather than raising: that sweep is expected to be filled in over several
    benchmark runs.
    """
    heights: tuple[int, ...] = ()
    rows: dict[str, list[Optional[float]]] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if "&" not in stripped:
            continue
        cells = stripped.removesuffix(r"\\").split("&")
        if stripped.startswith("$h$"):
            heights = tuple(int(cell.strip()) for cell in cells[1:])
            continue
        if not heights or len(cells) != len(heights) + 1:
            continue
        values: list[Optional[float]] = []
        for cell in cells[1:]:
            text = cell.strip()
            try:
                values.append(float(text))
            except ValueError:
                values.append(None)
        rows[cells[0].strip()] = values
    if not heights:
        raise ValueError(f"{path}: no $h$ header row found")
    return heights, rows


def parse_table(path: Path) -> dict[str, list[Optional[float]]]:
    """Return table values per height, using ``None`` for empty cells."""
    rows: dict[str, list[Optional[float]]] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if "&" not in stripped or stripped.startswith("$h$"):
            continue
        cells = stripped.removesuffix(r"\\").split("&")
        if len(cells) != len(HEIGHTS) + 1:
            continue
        label = cells[0].strip()
        values: list[Optional[float]] = []
        for cell in cells[1:]:
            text = cell.strip()
            values.append(None if not text else float(text))
        rows[label] = values
    return rows


def require(
    rows: dict[str, list[Optional[float]]], label: str, path: Path
) -> list[Optional[float]]:
    if label not in rows:
        raise KeyError(f"{path}: expected row {label!r}")
    return rows[label]


def optional_sum(values) -> Optional[float]:
    """Sum measured values, or return ``None`` if any input is missing."""
    values = list(values)
    return None if any(value is None for value in values) else sum(values)


def load_device_results(path: Path) -> dict[str, dict[int, dict]]:
    """Return {device: {merkle path length: normalised run}}.

    Accepts both result shapes: the node benchmark (``benchmarks/zk-proof.mjs``,
    which nests its height under ``configuration``) and the browser proving page
    (``e2e/scripts/proofs.js``, which reports it at the top level).
    """
    if path.is_dir():
        files = sorted(
            candidate
            for pattern in ("*prove_results*.json", "*prove_results*.txt")
            for candidate in path.glob(pattern)
        )
    else:
        files = [path]

    results: dict[str, dict[int, dict]] = {}
    for file in files:
        for data in parse_runs(file):
            run = normalise_run(data, file)
            device = results.setdefault(run["device"], {})
            if run["height"] in device:
                raise ValueError(
                    f"{file}: duplicate {run['device']} result for height {run['height']}"
                )
            device[run["height"]] = run
    return results


def normalise_run(data: dict, file: Path) -> dict:
    """Flatten one run of either benchmark into a common record."""
    configuration = data.get("configuration") or {}
    height = data.get("merklePathLength", configuration.get("merklePathLength"))
    if height is None:
        raise ValueError(f"{file}: a run has no merklePathLength")
    height = int(height)

    device = device_of(data)
    if data.get("prover") == "vega":
        device += VEGA_SUFFIX
    run = {"height": height, "device": device, "source": file.name}
    for field, aliases in FIELD_ALIASES.items():
        summary = next((data[alias] for alias in aliases if alias in data), None)
        run[field] = None if summary is None else float(summary["mean"])
        if field in ("sig_proof_ms", "vega_proof_ms") and summary is not None:
            run["samples"] = summary.get("samples") or []
    run.setdefault("samples", [])
    # Vega derives its proving keys from the circuits (transparent setup), once per page load.
    run["setup_ms"] = None if data.get("setupMs") is None else float(data["setupMs"])
    run["proof_bytes"] = data.get("proofBytes")
    run["proof_kb"] = None if run["proof_bytes"] is None else run["proof_bytes"] / 1000
    # Only the node benchmark verifies; the browser prover skips it.
    verification = data.get("verificationMs")
    run["verify_ms"] = None if verification is None else float(verification["mean"])

    drift = sample_drift(run["samples"])
    run["drift"] = drift
    if drift is not None and drift > 0.10:
        print(
            f"  warning: {file.name} ({run['device']} h={height}) is {drift:.0%} slower "
            f"over the course of its own samples -- the device is thermally "
            f"throttling and the mean understates it"
        )
    if data.get("stayedVisible") is False:
        print(
            f"  warning: {file.name} ({run['device']} h={height}) was recorded with "
            f"the tab backgrounded, so its timings are throttled"
        )
    return run


# Names given with --device (e2e/scripts/proofs.js) that are a device of the paper.
PAPER_DEVICE_NAMES = {"iphone17pro-safari": "iphone"}


def device_of(data: dict) -> str:
    """Identify which client a run came from."""
    if data.get("device"):
        # The phone of the paper under the name its columns and macros have.
        return PAPER_DEVICE_NAMES.get(str(data["device"]), str(data["device"]))
    agent = data.get("userAgent", "")
    if "iPhone" in agent:
        return "iphone"
    if "Android" in agent:
        return "android"
    return "server" if "configuration" in data else "unknown"


def sample_drift(samples: list[float]) -> Optional[float]:
    """Relative slowdown from the first to the last quarter of the samples.

    A phone that heats up mid-run reports a rising series, which makes the mean
    a function of how long the device has been working rather than of the
    workload.  Worth catching before it reaches a table.
    """
    if len(samples) < 8:
        return None
    window = max(2, len(samples) // 4)
    first = sum(samples[:window]) / window
    last = sum(samples[-window:]) / window
    return (last - first) / first


def parse_runs(file: Path) -> list[dict]:
    """Parse one browser prover file into a list of runs.

    Accepts a single JSON object, a JSON array of them, or the comma-separated
    sequence (trailing comma and all) you get from appending runs to one file.
    """
    text = file.read_text(encoding="utf-8").strip()
    try:
        data = json.loads(text)
    except json.JSONDecodeError:
        try:
            data = json.loads(f"[{text.rstrip().rstrip(',')}]")
        except json.JSONDecodeError as error:
            raise ValueError(
                f"{file}: not valid browser prover JSON, and not a comma-separated "
                f"sequence of runs either ({error})"
            ) from error
    return data if isinstance(data, list) else [data]


def tick_label(height: int) -> str:
    return f"$2^{{{height}}}$"


def fmt(value: Optional[float]) -> str:
    """Format a measured value for CSV, leaving unmeasured cells empty."""
    return "" if value is None else f"{value:.6g}"


def sigfig(value: Optional[float]) -> str:
    """Two significant figures, matching full_protocol_to_latex.py's tables."""
    if value is None:
        return ""
    if value == 0:
        return "0.0"
    decimals = 1 - math.floor(math.log10(abs(value)))
    return f"{round(value, decimals):.{max(0, decimals)}f}"


def compact_ms(value: float) -> str:
    """Compact magnitude label for a millisecond quantity.

    A full sweep runs from milliseconds to nearly an hour, so raw figures like
    "3500000" crowd the plot. The axis carries the unit; these carry the
    magnitude.
    """
    if value >= 1_000_000:
        return f"{value / 1_000_000:.3g}M"
    if value >= 1_000:
        return f"{value / 1_000:.3g}k"
    return sigfig(value)


def overhead_label(ratio: float) -> str:
    """The factor between two bars, rounded to the precision it deserves.

    A gap of 64,000x is not known to four figures, and printing it that way
    invites a reader to check the division; two significant figures, with a
    thousands separator via siunitx, says what the figure actually shows.
    """
    if ratio >= 100:
        return f"\\num{{{float(f'{ratio:.2g}'):.0f}}}$\\times$"
    return f"\\num{{{ratio:.2g}}}$\\times$"


def unit_label(milliseconds: float) -> str:
    """A duration carrying its own unit, for a figure whose two series sit
    thousands of times apart.

    The insertion axis is in seconds so the Zcash bars have readable ticks, but
    our values are milliseconds; without an explicit unit on each label a "1.9"
    beside a seconds axis reads as 1.9 seconds. A plain space, not \\,: the
    thin-space macro contains a comma, which the CSV writer then quotes and
    pgfplotstable reads back as part of the string.
    """
    if milliseconds >= 1_000:
        return f"{milliseconds / 1_000:.3g} s"
    return f"{sigfig(milliseconds)} ms"


# (csv column, row label in zcash_pir_insertion.tex, unit scale to
# milliseconds, label formatter).
ZCASH_INSERTION_ROWS = (
    ("zcash_rebuild", "Full Rebuild (s)", 1_000.0, compact_ms),
    ("pirsona_insert", r"\oursystem Insertion (ms)", 1.0, compact_ms),
)


def table_value(value: Optional[float]) -> str:
    """Milliseconds for the ZK table: whole numbers above 100, else one decimal.

    Two significant figures (what the server tables use, over a range from 1.6ms
    to 12s) would quantise a ~1000ms proof to the nearest 10 and collapse
    genuinely distinct measurements onto the same suspiciously round number.
    """
    if value is None:
        return ""
    return f"{value:.0f}" if abs(value) >= 100 else f"{value:.1f}"


def shown(path: Path) -> str:
    return str(path.relative_to(PAPER_ROOT)) if path.resolve().is_relative_to(PAPER_ROOT) else str(path)


def in_repo(path: Path) -> str:
    """A path as the messages show it: relative to the repository root."""
    path = path.resolve()
    return str(path.relative_to(ZK_PASSKEYS)) if path.is_relative_to(ZK_PASSKEYS) else str(path)


def write_csv(path: Path, fieldnames: list[str], records: list[dict[str, object]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=fieldnames, lineterminator="\n")
        writer.writeheader()
        writer.writerows(records)
    print(f"Wrote {shown(path)}")


def ohttp_overhead(e2e_results: Path, profile: str = "constrained") -> float:
    """Relative byte overhead of the Oblivious HTTP relay on the PIR and proof requests,
    from the end-to-end runs through the relay and direct (0 if they are missing)."""
    sums = {}
    for transport in ("relay", "direct"):
        path = e2e_results / E2E_LAPTOP / f"h20-{profile}-{transport}.json"
        if not path.is_file():
            print(f"  no {shown(path)}; the latency figure's link model assumes no relay overhead")
            return 0.0
        requests = json.loads(path.read_text(encoding="utf-8"))["summary"]["requests"]
        sums[transport] = sum(requests[r]["bytesUp"] + requests[r]["bytesDown"] for r in E2E_PIR_REQUESTS if r in requests)
    return sums["relay"] / sums["direct"] - 1


def e2e_segments(e2e_results: Path, devices: list[str], profile: str = "constrained", transport: str = "relay") -> dict[int, dict[str, float]]:
    """Measured segments (seconds) per height from the end-to-end series with the split proof
    (scripts/e2e_to_csv.py), for the latency figure on the link. Per height, the first of
    ``devices`` with a series is used; its name is under "device". Heights no device measured
    are absent (the model stays)."""
    import sys

    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
    import e2e_to_csv as e

    if not e2e_results.is_dir():
        return {}
    out: dict[int, dict] = {}
    rank = {d: i for i, d in enumerate(devices)}
    for s in sorted(e.load(e2e_results), key=lambda s: rank.get(s["device"], len(rank))):
        if s["device"] not in rank or s["height"] in out:
            continue
        if (s["profile"], s["transport"], s["form"]) != (profile, transport, "split") or not s["data"]["summary"].get("verified"):
            continue
        seg = e.segments(s, e.interaction_model(s["data"]["runs"], e.INTERACTION_MS))
        if seg:
            out[s["height"]] = {k: v / 1000 for k, v in seg.items()} | {
                "total": s["data"]["summary"]["medianMs"]["tapToVerified"] / 1000,
                "total_sd": e.total_sd(s["data"]["runs"]) / 1000, "device": s["device"]}
    return out


def transfer_s(megabytes: float, link_mbit: float, rtt_s: float, overhead: float) -> float:
    """One request on the constrained link: its bytes (up and down) plus a round trip."""
    return megabytes * (1 + overhead) * 8 / link_mbit + rtt_s


def build_latency(
    benchmarks: Path,
    out_dir: Path,
    runs: dict[int, dict],
    fallback: str,
    verify_ms: dict[int, float],
    proof_kb: Optional[dict[int, float]] = None,
    link_mbit: Optional[float] = None,
    rtt_s: float = LINK_RTT_S,
    overhead: float = 0.0,
    measured: Optional[dict[int, dict[str, float]]] = None,
    link_name: str = "system-latency-link.csv",
) -> None:
    """Per-stage authentication latency, in seconds.

    ``runs`` holds the plot client's measurements, keyed by tree height, and
    ``verify_ms`` overrides the server table's verification row where measured.
    Without ``link_mbit`` this is the computation alone (``system-latency.csv``).
    With it, every request adds its transfer over that link (``transfer_s``), from
    the message sizes in network.tex (the proof's from ``proof_kb`` when given),
    written to ``system-latency-link.csv``. ``measured`` (height -> segments in seconds, from
    the end-to-end deployment, ``e2e_segments``) replaces the model at the heights it has:
    the column ``source`` says which each row is. ``link_name`` is the file written with
    ``link_mbit`` (``system-latency-link-server.csv`` is the composition alone, no ``measured``).
    """
    net_path = benchmarks / "network.tex"
    net_rows = parse_table(net_path)
    sizes = {column: list(require(net_rows, label, net_path)) for column, label in NETWORK_ROWS}
    if proof_kb:
        for index, height in enumerate(HEIGHTS):
            if height in proof_kb:
                sizes["zk_proof"][index] = proof_kb[height] / 1000

    path = benchmarks / "latency.tex"
    rows = parse_table(path)
    values = {
        column: [None if ms is None else ms / 1000 for ms in require(rows, label, path)]
        for column, label in LATENCY_ROWS
    }

    records = []
    for index, height in enumerate(HEIGHTS):
        stage = {column: values[column][index] for column, _ in LATENCY_ROWS}
        # Proof generation moves to the client device where we measured it.
        prover = "server"
        if height in runs:
            prover = "device"
            source = runs[height]
        elif runs and fallback == "nearest":
            prover = "device-est"
            source = runs[min(runs, key=lambda measured: abs(measured - height))]
        else:
            source = None
        if source is not None:
            if source["sig_proof_ms"] is not None:
                stage["sig_proof"] = source["sig_proof_ms"] / 1000
            if source["acc_proof_ms"] is not None:
                stage["acc_proof"] = source["acc_proof_ms"] / 1000
        if height in verify_ms:
            stage["verify"] = verify_ms[height] / 1000

        kpir = optional_sum(
            stage[column] for column in ("kpir_query", "kpir_eval", "kpir_extract")
        )
        treepir = optional_sum(
            stage[column]
            for column in ("treepir_query", "treepir_eval", "treepir_extract")
        )
        size = {column: sizes[column][index] for column, _ in NETWORK_ROWS}
        net = {} if link_mbit is None else {
            "upload": transfer_s(size["pubparams"], link_mbit, rtt_s, overhead),
            "net_kpir": transfer_s(size["kpir_query"] + size["kpir_response"], link_mbit, rtt_s, overhead),
            "net_treepir": transfer_s(size["treepir_query"] + size["treepir_response"], link_mbit, rtt_s, overhead),
            "net_proof": transfer_s(size["zk_proof"], link_mbit, rtt_s, overhead),
        }
        if net:
            # Each PIR request split into its two directions for the figure: the query goes out
            # before the server computes, the response comes back after; half a round trip each.
            for request, query, response in (("kpir", "kpir_query", "kpir_response"), ("treepir", "treepir_query", "treepir_response")):
                net[f"net_{request}_query"] = transfer_s(size[query], link_mbit, rtt_s / 2, overhead)
                net[f"net_{request}_response"] = transfer_s(size[response], link_mbit, rtt_s / 2, overhead)
        compute_total = total = None
        if kpir is not None and treepir is not None and stage["sig_proof"] is not None:
            # The client proves the signature statement while the server answers the
            # Merkle-path queries, so the two overlap on the critical path.
            compute_total = optional_sum(
                (stage["pubparams"], kpir, max(treepir, stage["sig_proof"]), stage["acc_proof"], stage["verify"])
            )
            total = compute_total if not net else optional_sum(
                (
                    stage["pubparams"],
                    net["upload"],
                    kpir + net["net_kpir"],
                    max(treepir + net["net_treepir"], stage["sig_proof"]),
                    stage["acc_proof"],
                    net["net_proof"],
                    stage["verify"],
                )
            )
        record: dict[str, object] = {
            "h": height,
            "label": tick_label(height),
            "credentials": 2**height,
            "prover": prover,
            **{column: fmt(value) for column, value in stage.items()},
            "kpir": fmt(kpir),
            "treepir": fmt(treepir),
            **{column: fmt(value) for column, value in net.items()},
            **({"compute_total": fmt(compute_total)} if net else {}),
            "total": fmt(total),
            **({"total_sd": 0, "source": "model", "measured": 0, "missing": 0} if net else {}),
        }
        if net and measured and height in measured:
            m = measured[height]
            record.update({column: fmt(m[column]) for column in (
                "pubparams", "upload", "net_kpir_query", "kpir", "net_kpir_response", "net_treepir_query", "treepir",
                "net_treepir_response", "sig_proof", "acc_proof", "net_proof", "verify")})
            record.update({
                "prover": "e2e",
                "net_kpir": fmt(m["net_kpir_query"] + m["net_kpir_response"]),
                "net_treepir": fmt(m["net_treepir_query"] + m["net_treepir_response"]),
                "compute_total": fmt(m["pubparams"] + m["kpir"] + max(m["treepir"], m["sig_proof"]) + m["acc_proof"] + m["verify"]),
                "total": fmt(m["total"]),
                "total_sd": fmt(m["total_sd"]),
                "source": f"measured:{m['device']}",
                "measured": 1,
            })
        records.append(record)

    fieldnames = ["h", "label", "credentials", "prover"] + [column for column, _ in LATENCY_ROWS] + ["kpir", "treepir"]
    if link_mbit is None:
        write_csv(out_dir / "system-latency.csv", fieldnames + ["total"], records)
        write_latency_table(out_dir, values, records)
    else:
        fieldnames += ["upload", "net_kpir", "net_treepir", "net_proof", "net_kpir_query", "net_kpir_response",
                       "net_treepir_query", "net_treepir_response", "compute_total", "total", "total_sd", "source", "measured",
                       "missing"]
        write_csv(out_dir / link_name, fieldnames, records)


# The segments of a measured end-to-end series, in the order the link figure stacks them.
# (row label of the latency breakdown table, csv column of system-latency.csv).
LATENCY_TABLE_ROWS = (
    ("Public Params (ms)", "pubparams"),
    ("KPIR Query (ms)", "kpir_query"),
    ("KPIR Eval (ms)$^\\dagger$", "kpir_eval"),
    ("KPIR Extract (ms)", "kpir_extract"),
    ("TreePIR Query (ms)", "treepir_query"),
    ("TreePIR Eval (ms)$^\\dagger$", "treepir_eval"),
    ("TreePIR Extract (ms)", "treepir_extract"),
    ("ZK Signature Proof (ms)", "sig_proof"),
    ("ZK Accumulator Proof (ms)", "acc_proof"),
    ("ZK Proof Verification (ms)", "verify"),
)


def write_latency_table(out_dir: Path, server_values: dict[str, list], records: list[dict[str, object]]) -> None:
    """The latency breakdown table's body (table-latency.tex): the rows of system-latency.csv in
    milliseconds, two significant figures; the total is the figure's."""
    def cells(column: str) -> str:
        return " & ".join(sigfig(None if r[column] in ("", None) else float(r[column]) * 1000) for r in records)

    lines = [rf"{label} & {cells(column)} \\" for label, column in LATENCY_TABLE_ROWS]
    lines += [r"\hline", rf"Total Latency (ms) & {cells('total')}"]
    body = out_dir / "latency-table.tex"
    body.write_text(
        "% GENERATED by plots/gen_plot_data.py -- do not edit, run `make data`.\n"
        "% Table body only; the environment and caption live in plots/table-latency.tex.\n"
        + "\n".join(lines) + "\n", encoding="utf-8")
    print(f"Wrote {shown(body)}")


MEASURED_COLUMNS = ("pubparams", "upload", "net_kpir_query", "kpir", "net_kpir_response", "net_treepir_query", "treepir",
                    "net_treepir_response", "sig_proof", "acc_proof", "net_proof", "verify")


def build_latency_measured(out_dir: Path, measured: dict[int, dict[str, float]], name: str = "system-latency-link.csv") -> None:
    """The latency figure on the link from the measured end-to-end series alone: every height
    keeps its row, and one with no series has missing = 1 and zeros, which the figure leaves
    empty. Written as ``name``: system-latency-link.csv for a checkout without a server run (the
    composed heights need the server's tables), and the per-device variants
    system-latency-link-laptop.csv and -phone.csv."""
    fieldnames = ["h", "label", "credentials", "prover", *MEASURED_COLUMNS, "net_kpir", "net_treepir", "compute_total",
                  "total", "total_sd", "source", "measured", "missing"]
    records = []
    for height in HEIGHTS:
        record: dict[str, object] = {"h": height, "label": tick_label(height), "credentials": 2**height}
        m = measured.get(height)
        if m is None:
            record.update({column: 0 for column in fieldnames[4:]} | {"prover": "", "source": "", "missing": 1})
        else:
            record.update({column: fmt(m[column]) for column in MEASURED_COLUMNS})
            record.update({
                "prover": "e2e",
                "net_kpir": fmt(m["net_kpir_query"] + m["net_kpir_response"]),
                "net_treepir": fmt(m["net_treepir_query"] + m["net_treepir_response"]),
                "compute_total": fmt(m["pubparams"] + m["kpir"] + max(m["treepir"], m["sig_proof"]) + m["acc_proof"] + m["verify"]),
                "total": fmt(m["total"]),
                "total_sd": fmt(m["total_sd"]),
                "source": f"measured:{m['device']}",
                "measured": 1,
                "missing": 0,
            })
        records.append(record)
    write_csv(out_dir / name, fieldnames, records)


def ohttp_overhead_bytes(e2e_results: Path, profile: str = "constrained") -> Optional[float]:
    """Bytes the Oblivious HTTP relay adds to one authentication's messages (parameters, both PIR
    requests, proof; up and down), from the end-to-end runs through the relay and direct: its
    encapsulation, a constant per request. None if those runs are missing."""
    pair = relay_pair_requests(e2e_results, profile)
    if pair is None:
        return None
    sums = {t: sum(req[r]["bytesUp"] + req[r]["bytesDown"] for r in E2E_PIR_REQUESTS if r in req) for t, req in pair.items()}
    return sums["relay"] - sums["direct"]


def relay_pair_requests(e2e_results: Path, profile: str = "constrained") -> Optional[dict[str, dict]]:
    """{"relay": requests, "direct": requests} of one device and height measured both ways on this
    link: the largest such height on a phone (the paper's: 2^28), else on the laptop. None if
    there is no such pair."""
    pairs = {}
    for path in sorted(e2e_results.glob(f"*/h*-{profile}-relay.json")) if e2e_results.is_dir() else []:
        direct = path.with_name(path.name.replace("-relay.json", "-direct.json"))
        if direct.is_file():
            device, height = path.parent.name, int(path.name[1:].split("-")[0])
            pairs[(device != E2E_LAPTOP, height)] = (path, direct)
    if not pairs:
        return None
    relay, direct = pairs[max(pairs)]
    return {t: json.loads(f.read_text(encoding="utf-8"))["summary"]["requests"] for t, f in (("relay", relay), ("direct", direct))}


# A message of the network table on the wire: (CSV column, end-to-end request, direction).
E2E_MESSAGES = (
    ("pubparams", "/v1/pir/params", "bytesUp"),
    ("kpir_query", "/v1/pir/lookup", "bytesUp"),
    ("kpir_response", "/v1/pir/lookup", "bytesDown"),
    ("treepir_query", "/v1/pir/path", "bytesUp"),
    ("treepir_response", "/v1/pir/path", "bytesDown"),
    ("zk_proof", "/widget/:id/verify/proof", "bytesUp"),
)


def e2e_message_bytes(e2e_results: Path, devices: list[str], profile: str = "constrained") -> dict[int, dict[str, float]]:
    """{height: {column: megabytes}}: the messages of one authentication as the end-to-end series
    sent them (median bytes per request). Per height the first of ``devices`` with a series
    through the relay; what the relay's encapsulation adds to each message (a relayed series
    minus the direct one of the same device and height, ``relay_pair_requests``; a constant per
    request) is taken off, since the table has a row for it. The proof's row is the proof submission: the request carrying both proofs (the
    WebAuthn assertion is a private input of the proof and is not sent). Heights without a series
    are absent."""
    import sys

    sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
    import e2e_to_csv as e

    if not e2e_results.is_dir():
        return {}
    series = [s for s in e.load(e2e_results) if s["profile"] == profile]
    pair = relay_pair_requests(e2e_results, profile) or {}
    def relay_adds(request: str, direction: str) -> float:
        if "relay" not in pair or "direct" not in pair:
            return 0.0
        return pair["relay"].get(request, {}).get(direction, 0) - pair["direct"].get(request, {}).get(direction, 0)
    rank = {d: i for i, d in enumerate(devices)}
    out: dict[int, dict[str, float]] = {}
    for s in sorted(series, key=lambda s: rank.get(s["device"], len(rank))):
        if s["device"] not in rank or s["transport"] != "relay" or s["height"] in out:
            continue
        requests = s["data"]["summary"]["requests"]
        if all(request in requests for _, request, _ in E2E_MESSAGES):
            out[s["height"]] = {column: (requests[request][direction] - relay_adds(request, direction)) / 1e6
                                for column, request, direction in E2E_MESSAGES}
    return out


# The network table (table-network.tex): (row label, CSV column, unit), in the paper's order.
NETWORK_TABLE_ROWS = (
    ("Public Params", "pubparams", "MB"),
    ("TreePIR Query", "treepir_query", "KB"),
    ("TreePIR Response", "treepir_response", "KB"),
    ("KPIR Query", "kpir_query", "KB"),
    ("KPIR Response", "kpir_response", "KB"),
    ("Proof submission", "zk_proof", "KB"),
)


def kb_value(kilobytes: float) -> str:
    """Kilobytes for the network table: two significant figures, like the benchmark's sizes."""
    return sigfig(kilobytes)


def build_network(benchmarks: Path, out_dir: Path, proof_kb: Optional[dict[int, float]] = None,
                  ohttp_bytes: Optional[float] = None, wire: Optional[dict[int, dict[str, float]]] = None) -> None:
    """Per-message communication cost of one authentication, in megabytes, and the network table.

    ``proof_kb`` ({height: KB}) replaces the proof size of the server table, which is the
    Noir proof's, when the paper reports another proof system (Vega). ``ohttp_bytes``, what the
    Oblivious HTTP relay adds to these messages (``ohttp_overhead_bytes``, the same at every
    height), becomes a row of the table, counted in its total; without an end-to-end run the row
    is left out. ``wire`` (``e2e_message_bytes``) replaces a height's messages by what the
    end-to-end series sent, so that the table is what crosses the network; a height without a
    series keeps the benchmark's PIR messages (the same code produces them) and gets the proof
    submission's size, which does not depend on the height, from the heights that have one.
    """
    path = benchmarks / "network.tex"
    rows = parse_table(path)
    values = {column: list(require(rows, label, path)) for column, label in NETWORK_ROWS}
    if proof_kb and "zk_proof" in values:
        for index, height in enumerate(HEIGHTS):
            if height in proof_kb:
                values["zk_proof"][index] = proof_kb[height] / 1000
    if wire:
        submission = max(w["zk_proof"] for w in wire.values())
        for index, height in enumerate(HEIGHTS):
            if height in wire:
                for column, megabytes in wire[height].items():
                    if column in values:
                        values[column][index] = megabytes
            elif "zk_proof" in values:
                values["zk_proof"][index] = submission

    records = []
    for index, height in enumerate(HEIGHTS):
        stage = {column: values[column][index] for column, _ in NETWORK_ROWS}
        records.append(
            {
                "h": height,
                "label": tick_label(height),
                "credentials": 2**height,
                **{column: fmt(value) for column, value in stage.items()},
                "total": fmt(optional_sum(stage.values())),
            }
        )

    fieldnames = (
        ["h", "label", "credentials"]
        + [column for column, _ in NETWORK_ROWS]
        + ["total"]
    )
    write_csv(out_dir / "system-network.csv", fieldnames, records)

    lines = []
    for label, column, unit in NETWORK_TABLE_ROWS:
        scale, show = (1, sigfig) if unit == "MB" else (1000, kb_value)
        cells = " & ".join(show(values[column][index] * scale) for index in range(len(HEIGHTS)))
        lines.append(rf"{label} ({unit}) & {cells} \\")
    relay_mb = 0.0
    if ohttp_bytes is not None:
        relay_mb = ohttp_bytes / 1e6
        cells = " & ".join(kb_value(ohttp_bytes / 1000) for _ in HEIGHTS)
        lines.append(rf"Oblivious HTTP (KB) & {cells} \\")
    lines += [r"\hline", r"\hline"]
    totals = [optional_sum(values[column][index] for column, _ in NETWORK_ROWS) for index in range(len(HEIGHTS))]
    lines.append("Total (MB) & " + " & ".join(sigfig(None if t is None else t + relay_mb) for t in totals))
    body = out_dir / "network-table.tex"
    body.write_text(
        "% GENERATED by plots/gen_plot_data.py -- do not edit, run `make data`.\n"
        "% Table body only; the environment and caption live in plots/table-network.tex.\n"
        + "\n".join(lines) + "\n",
        encoding="utf-8",
    )
    print(f"Wrote {shown(body)}")


def build_zcash_insertion(tables: Path, out_dir: Path) -> None:
    """Cost of admitting one credential: the Zcash baseline against ours."""
    _build_zcash_comparison(
        tables / "zcash_pir_insertion.tex",
        ZCASH_INSERTION_ROWS,
        out_dir / "zcash-insertion.csv",
    )


def _build_zcash_comparison(path: Path, row_spec, out_path: Path) -> None:
    """One CSV pairing the Zcash baseline against ours, height by height.

    Only heights where both systems have a measurement are emitted, so a
    partially-run sweep produces a shorter figure rather than a misleading one.
    """
    heights, rows = parse_table_heights(path)
    series = {}
    for column, label, scale, _ in row_spec:
        if label not in rows:
            raise KeyError(f"{path}: expected row {label!r}")
        series[column] = [None if v is None else v * scale for v in rows[label]]

    records = []
    for index, height in enumerate(heights):
        values = {column: series[column][index] for column, _, _, _ in row_spec}
        if any(value is None for value in values.values()):
            continue
        record = {
            "h": height,
            "label": tick_label(height),
            "credentials": 2**height,
        }
        formatters = {column: fn for column, _, _, fn in row_spec}
        for column, value in values.items():
            record[column] = fmt(value)
            # Labels are precomputed rather than formatted by pgfplots: the
            # values span four orders of magnitude, so a single numeric format
            # cannot serve both ends of the axis.
            record[f"{column}_label"] = formatters[column](value)
        # Factor between the two bars, larger over smaller: the annotation
        # states the size of the gap, and which bar is taller is evident from
        # the figure. Hardcoding it in the .tex would rot silently on a re-run.
        ordered = sorted(values.values())
        if ordered[0] > 0:
            ratio = ordered[-1] / ordered[0]
            record["overhead"] = fmt(ratio)
            record["overhead_label"] = overhead_label(ratio)
        else:
            record["overhead"] = ""
            record["overhead_label"] = ""
        records.append(record)

    if not records:
        print(f"  {path.name}: no height has both systems measured; skipping")
        return

    skipped = len(heights) - len(records)
    if skipped:
        print(f"  {path.name}: {skipped} height(s) not yet measured for both systems")

    fieldnames = ["h", "label", "credentials"]
    for column, _, _, _ in row_spec:
        fieldnames += [column, f"{column}_label"]
    fieldnames += ["overhead", "overhead_label"]
    write_csv(out_path, fieldnames, records)


def load_vega_native(path: Path) -> dict[int, dict]:
    """{depth: native split-pair verification (ms) and proof size (KB)}."""
    if not path.is_file():
        print(f"  no native Vega results at {in_repo(path)} (make laptop writes them)")
        return {}
    native = {}
    for run in parse_runs(path):
        native[int(run["merklePathLength"])] = {
            # Medians: a ~20 ms native verify is sensitive to a single scheduler hiccup.
            "verify_ms": float(run["signatureVerificationMs"]["median"])
            + float(run["accumulatorVerificationMs"]["median"]),
            "proof_kb": (run["signatureProofBytes"] + run["accumulatorProofBytes"]) / 1000,
        }
    return native


def build_zk_table_vega(
    out_dir: Path,
    devices: dict[str, dict[int, dict]],
    vega_native: dict[int, dict],
) -> None:
    """The ZK table with Vega numbers only, in the Noir table's layout.

    One block per client device with the signature and accumulator proof times
    (Vega has no separate witness step: synthesis is part of proving), then the
    relying party's verification (native Rust) and the size of the proof pair.
    """
    vega = [name for name in DEVICE_LABELS if name.endswith(VEGA_SUFFIX) and name in devices]
    vega += [name for name in sorted(devices) if name.endswith(VEGA_SUFFIX) and name not in vega]
    rows = (("Sig. proof (ms)", "sig_proof_ms"), ("Accum. proof (ms)", "acc_proof_ms"))
    # In the CSV only (the text reports it, scripts/numbers_to_tex.py): deriving the proving keys.
    csv_fields = [field for _, field in rows] + ["setup_ms"]

    records = []
    for height in HEIGHTS:
        record: dict[str, object] = {"h": height, "credentials": 2**height}
        for name in vega:
            run = devices[name].get(height, {})
            for field in csv_fields:
                value = run.get(field)
                record[f"{name}_{field}"] = "" if value is None else fmt(value)
        native = vega_native.get(height, {})
        for field in ("verify_ms", "proof_kb"):
            value = native.get(field)
            record[field] = "" if value is None else fmt(value)
        records.append(record)
    fieldnames = ["h", "credentials"]
    for name in vega:
        fieldnames += [f"{name}_{field}" for field in csv_fields]
    fieldnames += ["verify_ms", "proof_kb"]
    write_csv(out_dir / "zk-results.csv", fieldnames, records)

    lines = []
    for name in vega:
        # "Vega: Apple M5 Pro (Chrome)" -> "Apple M5 Pro (Chrome)": the whole table is Vega.
        label = device_label(name).removeprefix("Vega: ")
        lines.append(rf"\emph{{{label}}} " + "& " * len(HEIGHTS) + r"\\")
        for row_label, field in rows:
            cells = " & ".join(
                table_value(devices[name].get(height, {}).get(field)) for height in HEIGHTS
            )
            lines.append(rf"\quad {row_label} & {cells} \\")
    lines.append(r"\hline")
    for row_label, field in (("Verification (ms)", "verify_ms"), ("Proof size (KB)", "proof_kb")):
        cells = " & ".join(table_value(vega_native.get(height, {}).get(field)) for height in HEIGHTS)
        lines.append(rf"{row_label} & {cells} \\")
    lines[-1] = lines[-1].removesuffix(r" \\")

    body = out_dir / "zk-table.tex"
    body.write_text(
        "% GENERATED by plots/gen_plot_data.py -- do not edit, run `make plots`.\n"
        "% Table body only; the environment and caption live in plots/table-zk.tex.\n"
        "% Vega only (--zk-table vega); --zk-table noir|both brings the Noir rows back.\n"
        + "\n".join(lines)
        + "\n",
        encoding="utf-8",
    )
    print(f"Wrote {shown(body)} (Vega only)")


def build_zk_table(
    benchmarks: Path,
    out_dir: Path,
    devices: dict[str, dict[int, dict]],
    verify_ms: dict[int, float],
    vega_native: dict[int, dict],
    suffix: str = "",
) -> None:
    """Zero-knowledge costs per tree height, one block per client device.

    ``suffix`` names a second pair of output files (``zk-results<suffix>.csv`` and
    ``zk-table<suffix>.tex``), used for the Noir table next to the Vega one.

    Only measured values are emitted.  A height with no run on a given device
    leaves that cell blank rather than borrowing a neighbour's numbers, so the
    table shows exactly what has been run where.
    """
    latency_path = benchmarks / "latency.tex"
    network_path = benchmarks / "network.tex"
    server_verify = require(parse_table(latency_path), "ZK Proof Verification (ms)", latency_path)
    proof_mb = require(parse_table(network_path), "ZK Proof (MB)", network_path)
    verification = [
        verify_ms.get(height, server_verify[index]) for index, height in enumerate(HEIGHTS)
    ]

    ordered = [name for name in DEVICE_LABELS if name in devices]
    ordered += [name for name in sorted(devices) if name not in DEVICE_LABELS]
    vega = [name for name in ordered if name.endswith(VEGA_SUFFIX)]
    ordered = [name for name in ordered if name not in vega]

    def proof_kb(index: int) -> Optional[float]:
        for name in ordered:
            run = devices[name].get(HEIGHTS[index])
            if run and run.get("proof_bytes"):
                return float(run["proof_bytes"]) / 1000
        value = proof_mb[index]
        return None if value is None else value * 1000

    records = []
    for index, height in enumerate(HEIGHTS):
        record: dict[str, object] = {"h": height, "credentials": 2**height}
        for name in ordered:
            run = devices[name].get(height)
            for _, field in ZK_CLIENT_ROWS:
                value = run and run.get(field)
                record[f"{name}_{field}"] = "" if value is None else fmt(value)
        record["verify_ms"] = fmt(verification[index])
        record["proof_kb"] = fmt(proof_kb(index))
        for name in vega:
            run = devices[name].get(height)
            for _, field in VEGA_CLIENT_ROWS:
                value = run and run.get(field)
                record[f"{name}_{field}"] = "" if value is None else fmt(value)
        if vega:
            native = vega_native.get(height, {})
            for field in ("verify_ms", "proof_kb"):
                value = native.get(field)
                record[f"vega_native_{field}"] = "" if value is None else fmt(value)
        records.append(record)

    fieldnames = ["h", "credentials"]
    for name in ordered:
        fieldnames += [f"{name}_{field}" for _, field in ZK_CLIENT_ROWS]
    fieldnames += ["verify_ms", "proof_kb"]
    for name in vega:
        fieldnames += [f"{name}_{field}" for _, field in VEGA_CLIENT_ROWS]
    if vega:
        fieldnames += ["vega_native_verify_ms", "vega_native_proof_kb"]
    write_csv(out_dir / f"zk-results{suffix}.csv", fieldnames, records)

    lines = []
    for name in ordered:
        label = device_label(name)
        # A plain row, not \multicolumn: TeX rejects \multicolumn as the first
        # thing in an \input-ed file inside a tabular ("Misplaced \omit").
        lines.append(rf"\emph{{{label}}} " + "& " * len(HEIGHTS) + r"\\")
        for row_label, field in ZK_CLIENT_ROWS:
            cells = " & ".join(
                table_value(devices[name].get(height, {}).get(field)) for height in HEIGHTS
            )
            lines.append(rf"\quad {row_label} & {cells} \\")
    lines.append(r"\hline")
    lines.append(
        "Verification (ms) & "
        + " & ".join(table_value(value) for value in verification)
        + r" \\"
    )
    lines.append(
        "Proof size (KB) & "
        + " & ".join(table_value(proof_kb(index)) for index in range(len(HEIGHTS)))
        + r" \\"
    )
    if vega:
        lines.append(r"\hline")
    for name in vega:
        label = device_label(name)
        lines.append(rf"\emph{{{label}}} " + "& " * len(HEIGHTS) + r"\\")
        for row_label, field in VEGA_CLIENT_ROWS:
            values = [devices[name].get(height, {}).get(field) for height in HEIGHTS]
            if all(value is None for value in values):
                continue
            cells = " & ".join(table_value(value) for value in values)
            lines.append(rf"\quad {row_label} & {cells} \\")
    if vega:
        for row_label, field in (("Vega verification (ms)", "verify_ms"), ("Vega proof size (KB)", "proof_kb")):
            cells = " & ".join(table_value(vega_native.get(height, {}).get(field)) for height in HEIGHTS)
            lines.append(rf"{row_label} & {cells} \\")
    # The tabular's last row takes no trailing \\ (it would add an empty row).
    lines[-1] = lines[-1].removesuffix(r" \\")

    body = out_dir / f"zk-table{suffix}.tex"
    body.write_text(
        "% GENERATED by plots/gen_plot_data.py -- do not edit, run `make plots`.\n"
        f"% Table body only; the environment and caption live in plots/table-zk{suffix}.tex.\n"
        + "\n".join(lines)
        + "\n",
        encoding="utf-8",
    )
    print(f"Wrote {shown(body)}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument(
        "--benchmarks",
        type=Path,
        default=DEFAULT_BENCHMARKS,
        help=f"directory holding latency.tex and network.tex (default: {DEFAULT_BENCHMARKS})",
    )
    parser.add_argument(
        "--device-results",
        type=Path,
        default=DEFAULT_DEVICE_RESULTS,
        help="browser prover result file, or a directory of them "
             f"(default: {DEFAULT_DEVICE_RESULTS})",
    )
    parser.add_argument(
        "--plot-device",
        default=None,
        help="which client's proving times the computation-only latency figure uses "
             "(default: laptop-chrome-vega, else m5-vega, else any Vega run; without -vega with --prover noir)",
    )
    parser.add_argument(
        "--link-device",
        default=None,
        help="which client's proving times the latency figure on the constrained link uses "
             "(default: iphone-vega, else iphone17pro-safari-vega, else the --plot-device; without -vega with --prover noir)",
    )
    parser.add_argument(
        "--verify-from",
        choices=("device", "server"),
        default="device",
        help="where verification times come from: a device run that measured "
             "them (default), or the server benchmark table",
    )
    parser.add_argument(
        "--device-fallback",
        choices=("nearest", "server"),
        default="nearest",
        help="what to use for heights with no device run: the nearest measured "
             "device height (default) or the server proving numbers",
    )
    parser.add_argument(
        "--prover",
        choices=("vega", "noir"),
        default="vega",
        help="proof system the paper reports (default: vega): picks the latency "
             "figure's client runs and verification, and the ZK table",
    )
    parser.add_argument(
        "--zk-table",
        choices=("vega", "noir", "both"),
        default=None,
        help="override which prover the ZK table reports (default: --prover)",
    )
    parser.add_argument(
        "--vega-native",
        type=Path,
        default=DEFAULT_VEGA_NATIVE,
        help=f"native Vega results from bench_split (default: {DEFAULT_VEGA_NATIVE})",
    )
    parser.add_argument(
        "--zcash-tables",
        type=Path,
        default=DEFAULT_ZCASH_TABLES,
        help="directory holding zcash_pir_insertion.tex "
             f"(default: {DEFAULT_ZCASH_TABLES})",
    )
    parser.add_argument(
        "--e2e-device",
        default="iphone17pro-safari,laptop-chrome",
        help="devices whose measured end-to-end series (constrained link, relay, split proof) replace the link "
             "model in system-latency-link.csv, in order of preference per height (default: %(default)s); "
             "heights without a series keep the model",
    )
    parser.add_argument(
        "--e2e-results",
        type=Path,
        default=DEFAULT_E2E_RESULTS,
        help="end-to-end results, for the relay's byte overhead in the latency figure's link model",
    )
    parser.add_argument("--link-mbit", type=float, default=LINK_MBIT, help="latency figure link bandwidth (default: %(default)s)")
    parser.add_argument("--link-rtt-ms", type=float, default=LINK_RTT_S * 1000, help="latency figure round trip (default: %(default)s)")
    parser.add_argument(
        "--out",
        type=Path,
        default=PAPER_ROOT / "plots" / "data",
        help="output directory for the generated CSV files",
    )
    args = parser.parse_args()

    # Only this checkout's own runs go in: an output whose inputs are not all there is skipped
    # (scripts/plots/compare.py shows it as not run). The paper's runs are in results/paper/ and
    # the plot data made from them in scripts/plots/data-paper/.
    benchmarks = args.benchmarks.expanduser().resolve()
    tables = (benchmarks / "latency.tex").is_file() and (benchmarks / "network.tex").is_file()
    # A Noir run alone (make noir) fills its rows into a copy of the paper's tables, whose PIR
    # rows are then still the paper's (scripts/run_all.sh marks that).
    server = tables and not (benchmarks / ".paper-pir-rows").exists()
    if not tables:
        print(f"  no latency.tex and network.tex in {in_repo(benchmarks)}/ (make server writes them)")
    elif not server:
        print(f"  the PIR rows in {in_repo(benchmarks)}/ are the paper's (no make server yet)")

    devices: dict[str, dict[int, dict]] = {}
    if args.device_results.exists():
        devices = load_device_results(args.device_results.expanduser().resolve())
    for name in sorted(devices):
        heights = ", ".join(str(height) for height in sorted(devices[name]))
        print(f"  {name}: h={heights}")
    if not devices:
        print(f"  no device proving runs in {in_repo(args.device_results.expanduser())}/ (make laptop writes one)")

    suffix = VEGA_SUFFIX if args.prover == "vega" else ""
    candidates = [name for name in sorted(devices) if name.endswith(VEGA_SUFFIX) == (args.prover == "vega")]

    def pick(preferred: list[str]) -> Optional[str]:
        for name in preferred + candidates:
            if name in devices and name in candidates:
                return name
        return None

    if args.plot_device is None:
        args.plot_device = pick([f"laptop-chrome{suffix}", f"m5{suffix}"])
    if args.link_device is None:
        args.link_device = pick([f"iphone{suffix}", f"iphone17pro-safari{suffix}", args.plot_device or ""])
    if args.zk_table is None:
        args.zk_table = args.prover
    vega_native = load_vega_native(args.vega_native.expanduser())

    def device_runs(name: Optional[str], option: str, figure: str) -> dict[int, dict]:
        if name is None:
            return {}
        runs = devices.get(name, {})
        if not runs:
            raise SystemExit(f"{option} {name!r} has no runs; available: " + (", ".join(sorted(devices)) or "none"))
        print(f"  {figure} uses '{name}' proving times")
        missing = [height for height in HEIGHTS if height not in runs]
        if missing and args.device_fallback == "nearest":
            print(
                f"  warning: no {name} run for h="
                + ", ".join(map(str, missing))
                + "; reusing the nearest measured height (marked device-est)"
            )
        return runs

    runs = device_runs(args.plot_device, "--plot-device", "latency figure (computation)")
    link_runs = device_runs(args.link_device, "--link-device", "latency figure (constrained link)")

    # The committed server benchmark measured verification with
    # UltraHonkBackend.verifyProof(), which re-derives the verification key from
    # the circuit on every call -- two orders of magnitude more than the
    # verification itself.  Prefer a run made with the fixed benchmark.
    verify_ms: dict[int, float] = {}
    if args.prover == "vega":
        # The relying party verifies the Vega pair natively (bench_split).
        verify_ms = {height: native["verify_ms"] for height, native in vega_native.items()}
    elif args.verify_from == "device":
        for name in [args.plot_device] + [n for n in sorted(devices) if not n.endswith(VEGA_SUFFIX)]:
            measured = {
                height: run["verify_ms"]
                for height, run in devices.get(name, {}).items()
                if run.get("verify_ms") is not None
            }
            if measured:
                verify_ms = measured
                print(f"  verification measured on '{name}'")
                break
        else:
            print("  no device measured verification; using the server table")

    proof_kb = {height: native["proof_kb"] for height, native in vega_native.items()} if args.prover == "vega" else None
    # With Vega, verification and the proof size come from the native run (make laptop).
    native_ok = args.prover != "vega" or bool(vega_native)

    def skip(output: str, needs: list[tuple[bool, str]]) -> bool:
        missing = [what for ok, what in needs if not ok]
        if missing:
            print(f"  skipping {output}: no " + ", ".join(missing))
        return bool(missing)

    server_need = (server, "server run (make server)")
    native_need = (native_ok, "native Vega run (make laptop)")
    if not skip("system-latency.csv", [server_need, (bool(runs), "device proving run (make laptop)"), native_need]):
        build_latency(benchmarks, args.out, runs, args.device_fallback, verify_ms)
    measured = e2e_segments(args.e2e_results.expanduser(), [d for d in args.e2e_device.split(",") if d])
    link_needs = [server_need, (bool(link_runs), "device proving run (make laptop)"), native_need]
    if all(ok for ok, _ in link_needs):
        overhead = ohttp_overhead(args.e2e_results.expanduser())
        print(f"  link model: {args.link_mbit:g} Mbit/s, {args.link_rtt_ms:g} ms round trip, Oblivious HTTP adds {overhead:.2%} bytes")
        for height in HEIGHTS:
            print(f"  link figure, 2^{height}: " + (f"measured end to end ({measured[height]['device']})" if height in measured
                                                   else "composed (no end-to-end series yet)"))
        build_latency(benchmarks, args.out, link_runs, args.device_fallback, verify_ms, proof_kb,
                      args.link_mbit, args.link_rtt_ms / 1000, overhead, measured)
    elif measured:
        # Without them the composed heights cannot be made; the measured ones still can.
        print("  system-latency-link.csv: only the heights measured end to end ("
              + ", ".join(f"2^{h}" for h in sorted(measured)) + "); the others need "
              + ", ".join(what for ok, what in link_needs if not ok))
        build_latency_measured(args.out, measured)
    else:
        skip("system-latency-link.csv", link_needs)
    # The same figure once per place the numbers come from, never mixed: composed from the
    # server's PIR tables and the device's proofs alone, and measured end to end on the laptop
    # and on a phone (any other device with end-to-end series).
    if not skip("system-latency-link-server.csv", link_needs):
        build_latency(benchmarks, args.out, link_runs, args.device_fallback, verify_ms, proof_kb,
                      args.link_mbit, args.link_rtt_ms / 1000, overhead, None, "system-latency-link-server.csv")
    e2e_results = args.e2e_results.expanduser()
    preferred = [d for d in args.e2e_device.split(",") if d]
    found = sorted(d.name for d in e2e_results.iterdir() if d.is_dir()) if e2e_results.is_dir() else []
    phones = [d for d in preferred + found if d != E2E_LAPTOP]
    for variant, devices_of_variant, step in (("laptop", [E2E_LAPTOP], "make server REMOTE=... E2E=1"), ("phone", phones, "make phone")):
        series = e2e_segments(e2e_results, devices_of_variant)
        if not skip(f"system-latency-link-{variant}.csv", [(bool(series), f"end-to-end series on the constrained link ({step})")]):
            print(f"  link figure ({variant}): measured end to end at " + ", ".join(f"2^{h}" for h in sorted(series)))
            build_latency_measured(args.out, series, f"system-latency-link-{variant}.csv")
    if not skip("system-network.csv", [server_need, native_need]):
        ohttp_bytes = ohttp_overhead_bytes(args.e2e_results.expanduser())
        print("  network table: " + (f"Oblivious HTTP adds {ohttp_bytes:.0f} bytes per authentication" if ohttp_bytes is not None
                                     else "no direct and relayed end-to-end series (make phone), so no Oblivious HTTP row"))
        wire = e2e_message_bytes(args.e2e_results.expanduser(), phones + [E2E_LAPTOP])
        print("  network table: " + ("messages as sent end to end at " + ", ".join(f"2^{h}" for h in sorted(wire)) + "; the benchmark's at the other heights"
                                     if wire else "no end-to-end series, so the benchmark's message sizes"))
        build_network(benchmarks, args.out, proof_kb, ohttp_bytes, wire)
    if args.zk_table == "vega":
        if any(name.endswith(VEGA_SUFFIX) for name in devices) or vega_native:
            build_zk_table_vega(args.out, devices, vega_native)
        else:
            print("  skipping zk-table.tex: no Vega run (make laptop)")
        # The Noir proofs are reported next to it (appendix), in files of their own.
        noir = {name: runs for name, runs in devices.items() if not name.endswith(VEGA_SUFFIX)}
        if noir and not skip("zk-table-noir.tex", [(tables, "Noir run (make laptop)")]):
            noir_verify: dict[int, float] = {}
            for name in ["m5"] + sorted(noir):
                measured = {
                    height: run["verify_ms"]
                    for height, run in noir.get(name, {}).items()
                    if run.get("verify_ms") is not None
                }
                if measured:
                    noir_verify = measured
                    break
            build_zk_table(benchmarks, args.out, noir, noir_verify, {}, suffix="-noir")
    else:
        if args.zk_table == "noir":
            devices = {name: runs for name, runs in devices.items() if not name.endswith(VEGA_SUFFIX)}
        if not skip("zk-table.tex", [server_need]):
            build_zk_table(benchmarks, args.out, devices, verify_ms, vega_native)

    zcash_tables = args.zcash_tables.expanduser()
    if (zcash_tables / "zcash_pir_insertion.tex").is_file():
        build_zcash_insertion(zcash_tables.resolve(), args.out)
    else:
        print(f"  skipping zcash-insertion.csv: no zcash_pir_insertion.tex in {in_repo(zcash_tables)}/ (make server writes it)")

if __name__ == "__main__":
    main()
