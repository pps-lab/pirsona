#!/usr/bin/env python3
"""Render the full_protocol Criterion results as a LaTeX latency table."""

import json
import math
import re
import subprocess
from html import escape
from pathlib import Path
from typing import Optional


HEIGHTS = (20, 22, 24, 26, 28)
CORES = 128
REPO_ROOT = Path(__file__).resolve().parent.parent
BENCHMARK_ROWS = (
    ("KPIR Query (ms)", "kpir_query_generation"),
    ("KPIR Eval (ms)$^\\dagger$", "kpir_server_evaluation"),
    ("KPIR Extract (ms)", "kpir_response_processing"),
    ("TreePIR Query (ms)", "treepir_query_generation"),
    ("TreePIR Eval (ms)$^\\dagger$", "treepir_server_evaluation"),
    ("TreePIR Extract (ms)", "treepir_response_processing"),
    ("ZK Proof Generation (ms)", "zk_proof_generation"),
)
LATENCY_COMPONENTS = (
    ("KPIR Query", "kpir_query_generation", "#9ecae1"),
    ("KPIR Eval", "kpir_server_evaluation", "#4292c6"),
    ("KPIR Extract", "kpir_response_processing", "#08519c"),
    ("TreePIR Query", "treepir_query_generation", "#a1d99b"),
    ("TreePIR Eval", "treepir_server_evaluation", "#41ab5d"),
    ("TreePIR Extract", "treepir_response_processing", "#006d2c"),
    ("ZK Proof Generation", "zk_proof_generation", "#cb181d"),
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


def criterion_mean(estimates: Path) -> Optional[float]:
    """Return Criterion's latest mean point estimate in nanoseconds."""
    if not estimates.is_file():
        return None
    try:
        data = json.loads(estimates.read_text(encoding="utf-8"))
        return float(data["mean"]["point_estimate"])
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


def server_network_costs() -> dict[int, dict[str, int]]:
    result = subprocess.run(
        ["cargo", "test", "find_server_network_costs", "--", "--nocapture"],
        cwd=REPO_ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    pattern = re.compile(
        r"height (?P<height>\d+):\s*"
        r"public parameters: (?P<public_params>\d+) bytes\s*"
        r"KPIR additional queries: (?P<kpir_query>\d+) bytes\s*"
        r"KPIR response \(maximum\): (?P<kpir_response>\d+) bytes\s*"
        r"TreePIR additional queries: (?P<treepir_query>\d+) bytes\s*"
        r"TreePIR response: (?P<treepir_response>\d+) bytes"
    )
    costs = {
        int(match["height"]): {
            name: int(match[name])
            for name in (
                "public_params",
                "treepir_query",
                "treepir_response",
                "kpir_query",
                "kpir_response",
            )
        }
        for match in pattern.finditer(result.stdout)
    }
    missing_heights = set(HEIGHTS) - costs.keys()
    if missing_heights:
        raise ValueError(
            "find_server_network_costs did not report heights: "
            + ", ".join(map(str, sorted(missing_heights)))
        )
    return costs


def render_network_table(costs: dict[int, dict[str, int]]) -> str:
    network_rows = (
        ("Spiral Public Params (MB)", "public_params"),
        ("TreePIR Query (MB)", "treepir_query"),
        ("TreePIR Response (MB)", "treepir_response"),
        ("KPIR Query (MB)", "kpir_query"),
        ("KPIR Response (MB)", "kpir_response"),
    )
    rows = [
        render_row(label, [format_ms(costs[h][field] / 1_000_000) for h in HEIGHTS])
        for label, field in network_rows
    ]
    rows.append(render_row("ZK Proof (MB)", [""] * len(HEIGHTS)))
    rows.append("        \\hline")
    rows.append("        \\hline")
    rows.append(render_row("Total Communication (MB)", [""] * len(HEIGHTS)))
    body = "\n".join(rows)

    return rf"""\begin{{figure}}
    \centering
    \begin{{tabular}}{{l | c c c c c}}
        $h$& 20 & 22 & 24 & 26 & 28 \\
        \hline
{body}
    \end{{tabular}}
    \caption{{Network costs of \oursystem with Merkle Trees, TreePIR, and Spiral.}}
    \label{{fig:network-costs}}
\end{{figure}}"""


def render_mutations_table(criterion_dir: Path) -> str:
    def mutation_values(benchmark: str, divisor: float) -> list[str]:
        return [
            format_ms(
                None
                if (estimate := criterion_mean(
                    criterion_dir
                    / f"database {benchmark} height {height}"
                    / "new"
                    / "estimates.json"
                )) is None
                else estimate / divisor
            )
            for height in HEIGHTS
        ]

    rows = [
        render_row("Credential Insertion (ms)", mutation_values("insertion", 1_000_000)),
        render_row("Credential Removal (ms)", mutation_values("removal", 1_000_000)),
        "        \\hline",
        render_row("Rescaling (s)", mutation_values("rescaling", 1_000_000_000)),
    ]
    body = "\n".join(rows)

    return rf"""\begin{{figure}}
    \centering
    \begin{{tabular}}{{l | c c c c c}}
        $h$& 20 & 22 & 24 & 26 & 28 \\
        \hline
{body}
    \end{{tabular}}
    \caption{{Compute costs of maintaining the database of \oursystem with Merkle Trees, TreePIR, and Spiral.}}
    \label{{fig:db-maintenence-benchmarks}}
\end{{figure}}"""


def render_stacked_bar_svg(
    components: list[tuple[str, str, list[float]]],
    y_axis_label: str,
    title: str,
) -> str:
    width, height = 1000, 580
    left, top, plot_width, plot_height = 95, 55, 650, 430
    bottom = top + plot_height
    max_total = max(
        (sum(component[2][i] for component in components) for i in range(len(HEIGHTS))),
        default=0,
    )
    y_max = max_total * 1.1 if max_total else 1.0
    bar_width = 72
    gap = plot_width / len(HEIGHTS)

    svg = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        '<rect width="100%" height="100%" fill="white"/>',
        f'<text x="{left + plot_width / 2}" y="28" text-anchor="middle" font-family="sans-serif" font-size="20">{escape(title)}</text>',
    ]

    for tick in range(6):
        value = y_max * tick / 5
        y = bottom - plot_height * tick / 5
        svg.append(
            f'<line x1="{left}" y1="{y:.2f}" x2="{left + plot_width}" y2="{y:.2f}" stroke="#dddddd"/>'
        )
        svg.append(
            f'<text x="{left - 10}" y="{y + 5:.2f}" text-anchor="end" font-family="sans-serif" font-size="13">{escape(format_ms(value))}</text>'
        )

    svg.extend(
        [
            f'<line x1="{left}" y1="{top}" x2="{left}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
            f'<line x1="{left}" y1="{bottom}" x2="{left + plot_width}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
        ]
    )

    for i, benchmark_height in enumerate(HEIGHTS):
        x = left + gap * (i + 0.5) - bar_width / 2
        stacked_value = 0.0
        for _, color, values in components:
            value = values[i]
            segment_height = plot_height * value / y_max
            y = bottom - plot_height * (stacked_value + value) / y_max
            if value:
                svg.append(
                    f'<rect x="{x:.2f}" y="{y:.2f}" width="{bar_width}" height="{segment_height:.2f}" fill="{color}" stroke="white" stroke-width="0.5"/>'
                )
            stacked_value += value
        svg.append(
            f'<text x="{x + bar_width / 2:.2f}" y="{bottom + 23}" text-anchor="middle" font-family="sans-serif" font-size="14">{benchmark_height}</text>'
        )

    svg.append(
        f'<text x="{left + plot_width / 2}" y="{bottom + 58}" text-anchor="middle" font-family="sans-serif" font-size="15">height = log₂(# users)</text>'
    )
    svg.append(
        f'<text x="24" y="{top + plot_height / 2}" text-anchor="middle" font-family="sans-serif" font-size="15" transform="rotate(-90 24 {top + plot_height / 2})">{escape(y_axis_label)}</text>'
    )

    legend_x, legend_y = left + plot_width + 35, top + 15
    for i, (label, color, _) in enumerate(components):
        y = legend_y + i * 31
        svg.append(f'<rect x="{legend_x}" y="{y}" width="18" height="18" fill="{color}"/>')
        svg.append(
            f'<text x="{legend_x + 27}" y="{y + 14}" font-family="sans-serif" font-size="13">{escape(label)}</text>'
        )
    svg.append("</svg>")
    return "\n".join(svg)


def render_latency_graph(criterion_dir: Path) -> str:
    components = [
        (
            label,
            color,
            [
                (mean_milliseconds(criterion_dir, height, benchmark) or 0.0) / 1_000
                for height in HEIGHTS
            ],
        )
        for label, benchmark, color in LATENCY_COMPONENTS
    ]
    return render_stacked_bar_svg(components, "Latency (seconds)", "Authentication Latency")


def render_network_graph(costs: dict[int, dict[str, int]]) -> str:
    component_fields = (
        ("Spiral Public Params", "public_params", "#969696"),
        ("KPIR Query", "kpir_query", "#9ecae1"),
        ("KPIR Response", "kpir_response", "#2171b5"),
        ("TreePIR Query", "treepir_query", "#a1d99b"),
        ("TreePIR Response", "treepir_response", "#238b45"),
        ("ZK Proof", None, "#cb181d"),
    )
    components = [
        (
            label,
            color,
            [0.0 if field is None else costs[height][field] / 1_000_000 for height in HEIGHTS],
        )
        for label, field, color in component_fields
    ]
    return render_stacked_bar_svg(components, "Communication (MB)", "Network Costs")


def main() -> None:
    scripts_dir = Path(__file__).resolve().parent
    criterion_dir = REPO_ROOT / "target/criterion"
    latency_path = scripts_dir / "latency.tex"
    network_path = scripts_dir / "network.tex"
    mutations_path = scripts_dir / "mutations.tex"
    latency_graph_path = scripts_dir / "latency.svg"
    network_graph_path = scripts_dir / "network.svg"
    network_costs = server_network_costs()

    latency_path.write_text(
        render_table(criterion_dir) + "\n", encoding="utf-8"
    )
    network_path.write_text(
        render_network_table(network_costs) + "\n", encoding="utf-8"
    )
    mutations_path.write_text(
        render_mutations_table(criterion_dir) + "\n", encoding="utf-8"
    )
    latency_graph_path.write_text(
        render_latency_graph(criterion_dir) + "\n", encoding="utf-8"
    )
    network_graph_path.write_text(
        render_network_graph(network_costs) + "\n", encoding="utf-8"
    )
    print(f"Wrote {latency_path}")
    print(f"Wrote {network_path}")
    print(f"Wrote {mutations_path}")
    print(f"Wrote {latency_graph_path}")
    print(f"Wrote {network_graph_path}")


if __name__ == "__main__":
    main()
