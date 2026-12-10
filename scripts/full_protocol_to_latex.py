#!/usr/bin/env python3
"""Generate the LaTeX tables (latency, network, database maintenance) from the Criterion output
of the PIR benchmarks and from the Noir proof benchmark (benchmarks/zk-proof.mjs)."""

import argparse
import json
import math
import re
import shutil
import subprocess
import tempfile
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
    else:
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


if __name__ == "__main__":
    main()
