#!/usr/bin/env python3
"""Generate benchmark tables and stacked-bar figures."""

import argparse
import json
import math
import re
import shutil
import subprocess
import tempfile
from html import escape
from pathlib import Path
from typing import Optional


HEIGHTS = (20, 22, 24, 26, 28)
# Criterion names its groups full_protocol_h_<height>_c_<cores>, so this has to
# match the machine the benchmarks were run on. Override with --cores.
CORES = 128
ZK_ITERATIONS = 20
REPO_ROOT = Path(__file__).resolve().parent.parent
BENCHMARK_ROWS = (
    ("Public Parameter Generation (ms)", "pub_param_generation"),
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
    if values and not any(value.strip() for value in values):
        # A row of blank cells almost always means the Criterion group name did
        # not match: check --cores against the machine that produced the data.
        print(f"  warning: no data for row {label!r}; emitting an empty row")
    return f"        {label} & " + " & ".join(values) + r" \\"


def compile_circuit(height: int, output_path: Path) -> None:
    nargo = shutil.which("nargo")
    if nargo is None:
        raise RuntimeError(
            f"nargo is required to compile the height-{height} ZK circuit; install nargo and rerun"
        )

    circuits_dir = REPO_ROOT / "circuits"
    with tempfile.TemporaryDirectory(prefix=f"zk-passkeys-h{height}-") as directory:
        build_dir = Path(directory) / "circuits"
        shutil.copytree(
            circuits_dir,
            build_dir,
            ignore=shutil.ignore_patterns("target", "prover"),
        )
        utils_path = build_dir / "src/utils.nr"
        source = utils_path.read_text(encoding="utf-8")
        source, replacements = re.subn(
            r"pub global TREE_DEPTH: u32 = \d+;",
            f"pub global TREE_DEPTH: u32 = {height};",
            source,
        )
        if replacements != 1:
            raise ValueError("could not set TREE_DEPTH in circuits/src/utils.nr")
        utils_path.write_text(source, encoding="utf-8")
        subprocess.run([nargo, "compile"], cwd=build_dir, check=True)
        output_path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(build_dir / "target/pop_circuit.json", output_path)


def compile_accumulator_circuit(height: int, output_path: Path) -> None:
    nargo = shutil.which("nargo")
    if nargo is None:
        raise RuntimeError("nargo is required to compile the accumulator circuit")

    source_dir = REPO_ROOT / "accumulator-circuit"
    with tempfile.TemporaryDirectory(prefix=f"zk-passkeys-acc-h{height}-") as directory:
        build_dir = Path(directory) / "accumulator"
        shutil.copytree(source_dir, build_dir, ignore=shutil.ignore_patterns("target"))
        main_path = build_dir / "src/main.nr"
        source = main_path.read_text(encoding="utf-8")
        source, replacements = re.subn(
            r"pub global TREE_DEPTH: u32 = \d+;",
            f"pub global TREE_DEPTH: u32 = {height};",
            source,
        )
        if replacements != 1:
            raise ValueError("could not set accumulator TREE_DEPTH")
        main_path.write_text(source, encoding="utf-8")
        subprocess.run([nargo, "compile"], cwd=build_dir, check=True)
        output_path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(build_dir / "target/accumulator_circuit.json", output_path)


def run_zk_benchmarks(*, compile_circuits: bool = True) -> dict[int, dict[str, float]]:
    results = {}
    for height in HEIGHTS:
        signature_path = REPO_ROOT / "circuits/target" / f"signature_circuit_h_{height}.json"
        accumulator_path = REPO_ROOT / "circuits/target" / f"accumulator_circuit_h_{height}.json"
        if compile_circuits:
            compile_circuit(height, signature_path)
            compile_accumulator_circuit(height, accumulator_path)
        else:
            missing = [path for path in (signature_path, accumulator_path) if not path.is_file()]
            if missing:
                raise FileNotFoundError(
                    "missing precompiled ZK circuit artifact(s): "
                    + ", ".join(str(path) for path in missing)
                )
        result = subprocess.run(
            [
                "node",
                "zk-proof.mjs",
                "--json",
                "--iterations",
                str(ZK_ITERATIONS),
                "--height",
                str(height),
                "--signature-circuit",
                str(signature_path),
                "--accumulator-circuit",
                str(accumulator_path),
            ],
            cwd=REPO_ROOT / "benchmarks",
            check=True,
            capture_output=True,
            text=True,
        )
        try:
            data = json.loads(result.stdout)
            if data["configuration"]["merklePathLength"] != height:
                raise ValueError("ZK benchmark reported the wrong Merkle path length")
            results[height] = {
                "signature_generation_ms": float(data["signatureProofGenerationMs"]["mean"]),
                "accumulator_generation_ms": float(data["accumulatorProofGenerationMs"]["mean"]),
                "verification_ms": float(data["verificationMs"]["mean"]),
                "proof_bytes": float(data["proofBytes"]),
            }
        except (json.JSONDecodeError, KeyError, TypeError, ValueError) as error:
            raise ValueError(f"could not parse height-{height} ZK benchmark JSON: {error}") from error
    return results


def render_table(criterion_dir: Path, zk: dict[int, dict[str, float]]) -> str:
    rows = []
    for label, benchmark in BENCHMARK_ROWS[:-1]:
        values = [format_ms(mean_milliseconds(criterion_dir, h, benchmark)) for h in HEIGHTS]
        rows.append(render_row(label, values))

    rows.append(
        render_row(
            "ZK Signature Proof (ms)",
            [format_ms(zk[height]["signature_generation_ms"]) for height in HEIGHTS],
        )
    )
    rows.append(
        render_row(
            "ZK Accumulator Proof (ms)",
            [format_ms(zk[height]["accumulator_generation_ms"]) for height in HEIGHTS],
        )
    )
    rows.append(
        render_row(
            "ZK Proof Verification (ms)",
            [format_ms(zk[height]["verification_ms"]) for height in HEIGHTS],
        )
    )
    rows.append("        \\hline")
    totals = []
    for height in HEIGHTS:
        pir_values = [
            mean_milliseconds(criterion_dir, height, benchmark)
            for _, benchmark in BENCHMARK_ROWS[:-1]
        ]
        totals.append(
            ""
            if any(value is None for value in pir_values)
            else format_ms(
                sum(pir_values)
                + max(
                    zk[height]["signature_generation_ms"],
                    sum(pir_values[4:7]),
                )
                - sum(pir_values[4:7])
                + zk[height]["accumulator_generation_ms"]
                + zk[height]["verification_ms"]
            )
        )
    rows.append(render_row("Total Latency (ms)", totals))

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


def render_network_table(
    costs: dict[int, dict[str, int]], zk: dict[int, dict[str, float]]
) -> str:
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
    proof_mb = {height: zk[height]["proof_bytes"] / 1_000_000 for height in HEIGHTS}
    rows.append(
        render_row("ZK Proof (MB)", [format_ms(proof_mb[height]) for height in HEIGHTS])
    )
    rows.append("        \\hline")
    rows.append("        \\hline")
    rows.append(
        render_row(
            "Total Communication (MB)",
            [
                format_ms(sum(costs[height].values()) / 1_000_000 + proof_mb[height])
                for height in HEIGHTS
            ],
        )
    )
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
    heights: tuple[int, ...] = HEIGHTS,
) -> str:
    width, height = 1000, 580
    left, top, plot_width, plot_height = 95, 55, 650, 430
    bottom = top + plot_height
    max_total = max(
        (sum(component[2][i] for component in components) for i in range(len(heights))),
        default=0,
    )
    tick_interval = 2.0
    y_max = max(tick_interval, math.ceil(max_total / tick_interval) * tick_interval)
    bar_width = 72
    gap = plot_width / len(heights)

    svg = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        '<rect width="100%" height="100%" fill="white"/>',
        f'<text x="{left + plot_width / 2}" y="28" text-anchor="middle" font-family="sans-serif" font-size="20">{escape(title)}</text>',
    ]

    minor_interval = tick_interval / 5
    for minor_tick in range(int(y_max / minor_interval) + 1):
        value = minor_tick * minor_interval
        y = bottom - plot_height * value / y_max
        is_major = minor_tick % 5 == 0
        svg.append(
            f'<line x1="{left - (6 if is_major else 3)}" y1="{y:.2f}" x2="{left + plot_width}" y2="{y:.2f}" stroke="{"#dddddd" if is_major else "#eeeeee"}"/>'
        )
        if is_major:
            svg.append(
                f'<text x="{left - 10}" y="{y + 5:.2f}" text-anchor="end" font-family="sans-serif" font-size="13">{escape(format_ms(value))}</text>'
            )

    svg.extend(
        [
            f'<line x1="{left}" y1="{top}" x2="{left}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
            f'<line x1="{left}" y1="{bottom}" x2="{left + plot_width}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
        ]
    )

    for i, benchmark_height in enumerate(heights):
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
        users_millions = (1 << benchmark_height) / 1_000_000
        svg.append(
            f'<text x="{x + bar_width / 2:.2f}" y="{bottom + 23}" text-anchor="middle" font-family="sans-serif" font-size="14">{users_millions:.1f}</text>'
        )

    svg.append(
        f'<text x="{left + plot_width / 2}" y="{bottom + 58}" text-anchor="middle" font-family="sans-serif" font-size="15">Users (millions)</text>'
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


def table_rows(table: str) -> dict[str, list[Optional[float]]]:
    rows = {}
    for line in table.splitlines():
        if "&" not in line or line.lstrip().startswith("$h$"):
            continue
        cells = line.strip().removesuffix(r"\\").split("&")
        if len(cells) != len(HEIGHTS) + 1:
            continue
        label = cells[0].strip()
        values = [float(cell.strip()) if cell.strip() else None for cell in cells[1:]]
        rows[label] = values
    return rows


def replace_table_row(table: str, label: str, values: list[str]) -> str:
    replacement = render_row(label, values)
    lines = table.splitlines()
    for index, line in enumerate(lines):
        if line.strip().startswith(f"{label} &"):
            lines[index] = replacement
            return "\n".join(lines) + ("\n" if table.endswith("\n") else "")
    raise ValueError(f"could not find {label!r} in LaTeX table")


def replace_or_insert_table_row(
    table: str,
    label: str,
    values: list[str],
    *,
    before_label: str,
) -> str:
    if any(line.strip().startswith(f"{label} &") for line in table.splitlines()):
        return replace_table_row(table, label, values)

    lines = table.splitlines()
    insert_at = next(
        index
        for index, line in enumerate(lines)
        if line.strip().startswith(f"{before_label} &")
    )
    lines.insert(insert_at, render_row(label, values))
    return "\n".join(lines) + ("\n" if table.endswith("\n") else "")


def total_row(table: str, component_labels: tuple[str, ...]) -> list[str]:
    rows = table_rows(table)
    totals = []
    for index in range(len(HEIGHTS)):
        values = [rows[label][index] for label in component_labels]
        totals.append("" if any(value is None for value in values) else format_ms(sum(values)))
    return totals


def update_only_zk_data(
    latency_path: Path,
    network_path: Path,
    zk: dict[int, dict[str, float]],
) -> None:
    latency = latency_path.read_text(encoding="utf-8")
    signature_row = render_row(
        "ZK Signature Proof (ms)",
        [format_ms(zk[height]["signature_generation_ms"]) for height in HEIGHTS],
    )
    accumulator_row = render_row(
        "ZK Accumulator Proof (ms)",
        [format_ms(zk[height]["accumulator_generation_ms"]) for height in HEIGHTS],
    )
    if "ZK Proof Generation (ms) &" in latency:
        latency = "\n".join(
            [
                f"{signature_row}\n{accumulator_row}"
                if line.strip().startswith("ZK Proof Generation (ms) &")
                else line
                for line in latency.splitlines()
            ]
        ) + "\n"
    else:
        latency = replace_table_row(latency, "ZK Signature Proof (ms)", [format_ms(zk[h]["signature_generation_ms"]) for h in HEIGHTS])
        latency = replace_table_row(latency, "ZK Accumulator Proof (ms)", [format_ms(zk[h]["accumulator_generation_ms"]) for h in HEIGHTS])
    latency = replace_table_row(
        latency,
        "ZK Proof Verification (ms)",
        [format_ms(zk[height]["verification_ms"]) for height in HEIGHTS],
    )
    latency = replace_table_row(
        latency,
        "Total Latency (ms)",
        pipeline_totals(latency),
    )
    latency_path.write_text(latency, encoding="utf-8")

    network = network_path.read_text(encoding="utf-8")
    network = replace_table_row(
        network,
        "ZK Proof (MB)",
        [format_ms(zk[height]["proof_bytes"] / 1_000_000) for height in HEIGHTS],
    )
    network = replace_table_row(
        network,
        "Total Communication (MB)",
        total_row(
            network,
            (
                "Spiral Public Params (MB)",
                "TreePIR Query (MB)",
                "TreePIR Response (MB)",
                "KPIR Query (MB)",
                "KPIR Response (MB)",
                "ZK Proof (MB)",
            ),
        ),
    )
    network_path.write_text(network, encoding="utf-8")


def update_only_pir_data(
    latency_path: Path,
    network_path: Path,
    criterion_dir: Path,
    network_costs: dict[int, dict[str, int]],
) -> None:
    """Refresh PIR-derived rows while preserving all existing ZK measurements."""
    latency = latency_path.read_text(encoding="utf-8")
    for label, benchmark in BENCHMARK_ROWS[:-1]:
        values = [
            format_ms(mean_milliseconds(criterion_dir, height, benchmark))
            for height in HEIGHTS
        ]
        latency = replace_or_insert_table_row(
            latency,
            label,
            values,
            before_label="KPIR Query (ms)",
        )
    latency = replace_table_row(latency, "Total Latency (ms)", pipeline_totals(latency))
    latency_path.write_text(latency, encoding="utf-8")

    network = network_path.read_text(encoding="utf-8")
    network_rows = (
        ("Spiral Public Params (MB)", "public_params"),
        ("TreePIR Query (MB)", "treepir_query"),
        ("TreePIR Response (MB)", "treepir_response"),
        ("KPIR Query (MB)", "kpir_query"),
        ("KPIR Response (MB)", "kpir_response"),
    )
    for label, field in network_rows:
        network = replace_table_row(
            network,
            label,
            [format_ms(network_costs[height][field] / 1_000_000) for height in HEIGHTS],
        )
    network = replace_table_row(
        network,
        "Total Communication (MB)",
        total_row(
            network,
            tuple(label for label, _ in network_rows) + ("ZK Proof (MB)",),
        ),
    )
    network_path.write_text(network, encoding="utf-8")


def pipeline_totals(table: str) -> list[str]:
    rows = table_rows(table)
    totals = []
    for index in range(len(HEIGHTS)):
        kpir = [rows[label][index] for label in (
            "KPIR Query (ms)", "KPIR Eval (ms)$^\\dagger$", "KPIR Extract (ms)")]
        treepir = [rows[label][index] for label in (
            "TreePIR Query (ms)", "TreePIR Eval (ms)$^\\dagger$", "TreePIR Extract (ms)")]
        signature = rows["ZK Signature Proof (ms)"][index]
        accumulator = rows["ZK Accumulator Proof (ms)"][index]
        verification = rows["ZK Proof Verification (ms)"][index]
        public_params = rows["Public Parameter Generation (ms)"][index]
        values = [public_params] + kpir + treepir + [signature, accumulator, verification]
        totals.append(
            "" if any(value is None for value in values)
            else format_ms(public_params + sum(kpir) + max(sum(treepir), signature) + accumulator + verification)
        )
    return totals


def render_pipeline_svg(
    specs: tuple[tuple[str, str, str], ...],
    values: dict[str, list[float]],
    heights: tuple[int, ...],
) -> str:
    """Render the protocol timeline, with signature proving parallel to TreePIR."""
    width, height = 1060, 610
    left, top, plot_width, plot_height = 95, 55, 650, 450
    bottom = top + plot_height
    setup_names = ("Public Parameters",)
    kpir_names = ("KPIR Query", "KPIR Eval", "KPIR Extract")
    tree_names = ("TreePIR Query", "TreePIR Eval", "TreePIR Extract")
    totals = [
        sum(values[name][i] for name in setup_names)
        + sum(values[name][i] for name in kpir_names)
        + max(sum(values[name][i] for name in tree_names), values["Signature Proof"][i])
        + values["Accumulator Proof"][i]
        + values["Proof Verification"][i]
        for i in range(len(heights))
    ]
    tick_interval = 2.0
    y_max = max(tick_interval, math.ceil(max(totals) / tick_interval) * tick_interval)
    gap = plot_width / len(heights)
    bar_width = 88
    color = {label: fill for label, _, fill in specs}

    svg = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        '<rect width="100%" height="100%" fill="white"/>',
        f'<text x="{left + plot_width / 2}" y="28" text-anchor="middle" font-family="sans-serif" font-size="20">Authentication Latency</text>',
    ]
    minor_interval = tick_interval / 5
    for minor_tick in range(int(y_max / minor_interval) + 1):
        value = minor_tick * minor_interval
        y = bottom - plot_height * value / y_max
        is_major = minor_tick % 5 == 0
        svg.append(f'<line x1="{left - (6 if is_major else 3)}" y1="{y:.2f}" x2="{left + plot_width}" y2="{y:.2f}" stroke="{"#dddddd" if is_major else "#eeeeee"}"/>')
        if is_major:
            svg.append(f'<text x="{left - 10}" y="{y + 5:.2f}" text-anchor="end" font-family="sans-serif" font-size="13">{escape(format_ms(value))}</text>')
    svg.extend([
        f'<line x1="{left}" y1="{top}" x2="{left}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
        f'<line x1="{left}" y1="{bottom}" x2="{left + plot_width}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
    ])

    def rect(x: float, stage_bottom: float, value: float, width_: float, fill: str) -> None:
        if not value:
            return
        segment_height = plot_height * value / y_max
        y = bottom - plot_height * (stage_bottom + value) / y_max
        svg.append(f'<rect x="{x:.2f}" y="{y:.2f}" width="{width_:.2f}" height="{segment_height:.2f}" fill="{fill}" stroke="white" stroke-width="0.5"/>')

    for i, benchmark_height in enumerate(heights):
        x = left + gap * (i + 0.5) - bar_width / 2
        elapsed = 0.0
        for name in setup_names:
            rect(x, elapsed, values[name][i], bar_width, color[name])
            elapsed += values[name][i]
        for name in kpir_names:
            rect(x, elapsed, values[name][i], bar_width, color[name])
            elapsed += values[name][i]

        tree_elapsed = 0.0
        half_width = bar_width / 2
        for name in tree_names:
            rect(x, elapsed + tree_elapsed, values[name][i], half_width, color[name])
            tree_elapsed += values[name][i]
        rect(x + half_width, elapsed, values["Signature Proof"][i], half_width, color["Signature Proof"])
        elapsed += max(tree_elapsed, values["Signature Proof"][i])

        rect(x, elapsed, values["Accumulator Proof"][i], bar_width, color["Accumulator Proof"])
        elapsed += values["Accumulator Proof"][i]
        rect(x, elapsed, values["Proof Verification"][i], bar_width, color["Proof Verification"])
        users_millions = (1 << benchmark_height) / 1_000_000
        svg.append(f'<text x="{x + bar_width / 2:.2f}" y="{bottom + 23}" text-anchor="middle" font-family="sans-serif" font-size="14">{users_millions:.1f}</text>')

    svg.append(f'<text x="{left + plot_width / 2}" y="{bottom + 58}" text-anchor="middle" font-family="sans-serif" font-size="15">Users (millions)</text>')
    svg.append(f'<text x="24" y="{top + plot_height / 2}" text-anchor="middle" font-family="sans-serif" font-size="15" transform="rotate(-90 24 {top + plot_height / 2})">Latency (seconds)</text>')
    legend_x, legend_y = left + plot_width + 35, top + 10
    for index, (label, _, fill) in enumerate(specs):
        y = legend_y + index * 31
        svg.append(f'<rect x="{legend_x}" y="{y}" width="18" height="18" fill="{fill}"/>')
        svg.append(f'<text x="{legend_x + 27}" y="{y + 14}" font-family="sans-serif" font-size="13">{escape(label)}</text>')
    svg.append("</svg>")
    return "\n".join(svg)


def render_latency_graph(table: str) -> str:
    rows = table_rows(table)
    specs = (
        ("Public Parameters", "Public Parameter Generation (ms)", "#756bb1"),
        ("KPIR Query", "KPIR Query (ms)", "#9ecae1"),
        ("KPIR Eval", "KPIR Eval (ms)$^\\dagger$", "#4292c6"),
        ("KPIR Extract", "KPIR Extract (ms)", "#08519c"),
        ("TreePIR Query", "TreePIR Query (ms)", "#a1d99b"),
        ("TreePIR Eval", "TreePIR Eval (ms)$^\\dagger$", "#41ab5d"),
        ("TreePIR Extract", "TreePIR Extract (ms)", "#006d2c"),
        ("Signature Proof", "ZK Signature Proof (ms)", "#cb181d"),
        ("Accumulator Proof", "ZK Accumulator Proof (ms)", "#ef3b2c"),
        ("Proof Verification", "ZK Proof Verification (ms)", "#fb6a4a"),
    )
    complete_indices = [
        index for index in range(len(HEIGHTS))
        if all(rows[row_label][index] is not None for _, row_label, _ in specs)
    ]
    heights = tuple(HEIGHTS[index] for index in complete_indices)
    values = {
        label: [rows[row_label][index] / 1_000 for index in complete_indices]
        for label, row_label, _ in specs
    }
    return render_pipeline_svg(specs, values, heights)


def render_network_graph(table: str) -> str:
    rows = table_rows(table)
    graph_rows = (
        ("Spiral Public Params", "Spiral Public Params (MB)", "#969696"),
        ("KPIR Query", "KPIR Query (MB)", "#9ecae1"),
        ("KPIR Response", "KPIR Response (MB)", "#2171b5"),
        ("TreePIR Query", "TreePIR Query (MB)", "#a1d99b"),
        ("TreePIR Response", "TreePIR Response (MB)", "#238b45"),
        ("ZK Proof", "ZK Proof (MB)", "#cb181d"),
    )
    complete_indices = [
        index for index in range(len(HEIGHTS))
        if all(rows[row_label][index] is not None for _, row_label, _ in graph_rows)
    ]
    heights = tuple(HEIGHTS[index] for index in complete_indices)
    components = [
        (label, color, [rows[row_label][index] for index in complete_indices])
        for label, row_label, color in graph_rows
    ]
    return render_stacked_bar_svg(components, "Communication (MB)", "Network Costs", heights)


def double_svg_font_sizes(svg: str) -> str:
    """Return a presentation variant with every SVG font size doubled."""
    return re.sub(
        r'font-size="(?P<size>\d+(?:\.\d+)?)"',
        lambda match: f'font-size="{float(match["size"]) * 2:g}"',
        svg,
    )


def render_large_font_variant(svg: str) -> str:
    """Create a 2x-font variant with multiline legend labels."""
    svg = double_svg_font_sizes(svg)
    # Lower the 40px title so its ascenders are not clipped.
    svg = re.sub(
        r'(<text [^>]* y=")28("[^>]*font-size="40")',
        r'\g<1>45\g<2>',
        svg,
        count=1,
    )
    lines = svg.splitlines()
    canvas_width_match = re.search(r'<svg [^>]*width="(?P<width>\d+)"', svg)
    canvas_width = int(canvas_width_match["width"])
    legend_labels = [
        match["label"]
        for line in lines
        if (match := re.fullmatch(
            r'<text x="807" y="\d+"[^>]*>(?P<label>[^<]+)</text>', line
        ))
    ]
    available_legend_width = canvas_width - 807 - 12
    wrap_legend = [
        len(label) * 26 * 0.58 > available_legend_width
        for label in legend_labels
    ]
    legend_index = 0
    legend_top = None
    next_legend_y = None
    current_legend_y = None
    current_wrap = False
    for index, line in enumerate(lines):
        rect_match = re.fullmatch(r'(<rect x="780" y=")(?P<y>\d+)(".*)', line)
        if rect_match:
            if legend_top is None:
                legend_top = int(rect_match["y"])
                next_legend_y = legend_top
            current_legend_y = next_legend_y
            current_wrap = wrap_legend[legend_index]
            lines[index] = f'{rect_match.group(1)}{current_legend_y}{rect_match.group(3)}'
            next_legend_y += 55 if current_wrap else 36
            legend_index += 1
            continue

        text_match = re.fullmatch(
            r'<text x="807" y="\d+"(?P<attrs>[^>]*)>(?P<label>[^<]+)</text>',
            line,
        )
        if text_match and current_legend_y is not None:
            words = text_match["label"].split()
            split_at = (len(words) + 1) // 2
            first = " ".join(words[:split_at])
            second = " ".join(words[split_at:])
            y = current_legend_y + 21
            if current_wrap and second:
                lines[index] = (
                    f'<text x="807" y="{y}"{text_match["attrs"]}>'
                    f'<tspan x="807">{first}</tspan>'
                    f'<tspan x="807" dy="27">{second}</tspan></text>'
                )
            else:
                lines[index] = (
                    f'<text x="807" y="{y}"{text_match["attrs"]}>'
                    f'{text_match["label"]}</text>'
                )
    svg = "\n".join(lines)
    for height in HEIGHTS:
        users_millions = (1 << height) / 1_000_000
        svg = svg.replace(
            f">{users_millions:.1f}</text>",
            f">{users_millions:.0f}</text>",
        )
    return svg


def main() -> None:
    global CORES

    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--zk-only",
        action="store_true",
        help="update only ZK and derived total rows in the existing LaTeX tables",
    )
    mode.add_argument(
        "--pir-only",
        action="store_true",
        help="update only PIR/public-parameter rows and derived totals, preserving ZK data",
    )
    mode.add_argument(
        "--figures-from-tables",
        action="store_true",
        help="generate SVG figures from existing LaTeX tables without rerunning other benchmarks",
    )
    parser.add_argument(
        "--precompiled-zk",
        action="store_true",
        help="use existing height-specific circuit JSON files instead of running nargo",
    )
    parser.add_argument(
        "--cores",
        type=int,
        default=CORES,
        help=(
            "core count in the Criterion group names "
            "(full_protocol_h_<height>_c_<cores>); default %(default)s"
        ),
    )
    parser.add_argument(
        "--criterion-dir",
        type=Path,
        default=REPO_ROOT / "target/criterion",
        help="directory holding the Criterion output; default %(default)s",
    )
    args = parser.parse_args()
    CORES = args.cores

    scripts_dir = Path(__file__).resolve().parent
    criterion_dir = args.criterion_dir
    if not criterion_dir.is_dir():
        parser.error(f"criterion directory not found: {criterion_dir}")
    latency_path = scripts_dir / "latency.tex"
    network_path = scripts_dir / "network.tex"
    mutations_path = scripts_dir / "mutations.tex"
    latency_graph_path = scripts_dir / "latency.svg"
    network_graph_path = scripts_dir / "network.svg"
    latency_large_font_path = scripts_dir / "latency_2x_font.svg"
    network_large_font_path = scripts_dir / "network_2x_font.svg"

    if args.zk_only:
        update_only_zk_data(
            latency_path,
            network_path,
            run_zk_benchmarks(compile_circuits=not args.precompiled_zk),
        )
        print(f"Updated ZK data in {latency_path}")
        print(f"Updated ZK data in {network_path}")
    elif args.pir_only:
        update_only_pir_data(
            latency_path,
            network_path,
            criterion_dir,
            server_network_costs(),
        )
        print(f"Updated PIR data in {latency_path}")
        print(f"Updated PIR data in {network_path}")
    elif not args.figures_from_tables:
        zk = run_zk_benchmarks()
        network_costs = server_network_costs()
        latency_path.write_text(
            render_table(criterion_dir, zk) + "\n", encoding="utf-8"
        )
        network_path.write_text(
            render_network_table(network_costs, zk) + "\n", encoding="utf-8"
        )
        mutations_path.write_text(
            render_mutations_table(criterion_dir) + "\n", encoding="utf-8"
        )
        print(f"Wrote {latency_path}")
        print(f"Wrote {network_path}")
        print(f"Wrote {mutations_path}")

    if args.figures_from_tables or not args.zk_only:
        latency_svg = render_latency_graph(latency_path.read_text(encoding="utf-8"))
        network_svg = render_network_graph(network_path.read_text(encoding="utf-8"))
        latency_graph_path.write_text(latency_svg + "\n", encoding="utf-8")
        network_graph_path.write_text(network_svg + "\n", encoding="utf-8")
        latency_large_font_path.write_text(
            render_large_font_variant(latency_svg) + "\n", encoding="utf-8"
        )
        network_large_font_path.write_text(
            render_large_font_variant(network_svg) + "\n", encoding="utf-8"
        )
        print(f"Wrote {latency_graph_path}")
        print(f"Wrote {network_graph_path}")
        print(f"Wrote {latency_large_font_path}")
        print(f"Wrote {network_large_font_path}")


if __name__ == "__main__":
    main()
