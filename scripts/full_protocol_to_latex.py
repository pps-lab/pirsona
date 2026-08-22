#!/usr/bin/env python3
"""Render the full_protocol Criterion results as a LaTeX latency table."""

import argparse
import json
import math
from pathlib import Path
from typing import Optional


HEIGHTS = (20, 22, 24, 26, 28)
CORES = 128
BENCHMARK_ROWS = (
    ("KPIR Query (ms)", "kpir_query_generation"),
    ("KPIR Eval (ms)$^\\dagger$", "kpir_server_evaluation"),
    ("KPIR Extract (ms)", "kpir_response_processing"),
    ("TreePIR Query (ms)", "treepir_query_generation"),
    ("TreePIR Eval (ms)$^\\dagger$", "treepir_server_evaluation"),
    ("TreePIR Extract (ms)", "treepir_response_processing"),
    ("ZK Proof Generation (ms)", "zk_proof_generation"),
)


def mean_milliseconds(criterion_dir: Path, height: int, benchmark: str) -> Optional[float]:
    """Return Criterion's latest mean point estimate, which is stored in ns."""
    estimates = (
        criterion_dir
        / f"full_protocol_h_{height}_c_{CORES}"
        / benchmark
        / "new"
        / "estimates.json"
    )
    if not estimates.is_file():
        return None

    try:
        data = json.loads(estimates.read_text(encoding="utf-8"))
        return float(data["mean"]["point_estimate"]) / 1_000_000
    except (OSError, json.JSONDecodeError, KeyError, TypeError, ValueError) as error:
        raise ValueError(f"could not read Criterion estimate from {estimates}: {error}") from error


def format_ms(value: Optional[float]) -> str:
    if value is None:
        return ""
    if value == 0:
        return "0.0"
    decimal_places = 1 - math.floor(math.log10(abs(value)))
    rounded = round(value, decimal_places)
    return f"{rounded:.{max(0, decimal_places)}f}"


def render_row(label: str, values: list[str]) -> str:
    return f"        {label} & " + " & ".join(values) + r" \\"


def render_table(criterion_dir: Path) -> str:
    rows = []
    for label, benchmark in BENCHMARK_ROWS:
        values = [format_ms(mean_milliseconds(criterion_dir, h, benchmark)) for h in HEIGHTS]
        rows.append(render_row(label, values))

    # Proof verification and total latency are intentionally not populated: the
    # full_protocol benchmark currently provides no measurements for those rows.
    rows.append(render_row("ZK Proof Verification (ms)", [""] * len(HEIGHTS)))
    rows.append("        \\hline")
    rows.append(render_row("Total Latency (ms)", [""] * len(HEIGHTS)))

    body = "\n".join(rows)
    return rf"""\begin{{figure}}
    \centering
    \begin{{tabular}}{{l | c c c c c}}
        $h$& 20 & 22 & 24 & 26 & 28 \\
        \hline
        \hline
{body}
    \end{{tabular}}
    \caption{{A breakdown of the end-to-end latency of a single authentication under \oursystem with Merkle Trees, TreePIR, and Spiral. $^\dagger$ Maximum time it took any thread to finish, not total computation time.}}
    \label{{fig:latency-benchmarks}}
\end{{figure}}"""


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Convert 128-core full_protocol Criterion results to LaTeX."
    )
    parser.add_argument(
        "criterion_dir",
        nargs="?",
        type=Path,
        default=Path("target/criterion"),
        help="Criterion results directory (default: target/criterion)",
    )
    args = parser.parse_args()
    print(render_table(args.criterion_dir))


if __name__ == "__main__":
    main()
