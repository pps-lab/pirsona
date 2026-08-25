#!/usr/bin/env python3
"""Generate comparison tables for the Zcash nullifier-PIR baseline.

Emits LaTeX in the same shape as `scripts/full_protocol_to_latex.py` in the
root repository -- two significant figures, MB at 1e6, an `$h$` header row --
so the columns drop straight into the paper tables.

Reads Criterion estimates from this crate's `target/criterion`, Pirsona's from
the root crate's, and communication costs from the `find_zcash_pir_network_costs`
test's stdout.
"""

import argparse
import json
import math
import re
import subprocess
import sys
from pathlib import Path
from typing import Optional

CRATE_ROOT = Path(__file__).resolve().parent.parent
REPO_ROOT = CRATE_ROOT.parent

DEFAULT_HEIGHTS = (19, 20, 22, 24, 26, 28)

# Every stage a single insertion forces the Zcash architecture to repeat.
REBUILD_STAGES = (
    ("Punctured Ranges (ms)", "ranges_rebuild"),
    ("Leaf Commitment (ms)", "ranges_commit"),
    ("Tree Rebuild (ms)", "tree_rebuild"),
    ("Tier 0 Export (ms)", "tier0_export"),
    ("Tier 1 Export (ms)", "tier1_export"),
)

RETRIEVAL_PHASES = (
    ("Tier 0 Search (ms)", "tier0_search"),
    ("PIR Query (ms)", "ypir_query_gen"),
    ("PIR Eval (ms)", "ypir_server_eval"),
    ("PIR Extract (ms)", "ypir_decode"),
    ("Subtree Rebuild (ms)", "subtree_rebuild"),
)

NETWORK_ROWS = (
    ("Tier 0 Broadcast (MB)", "tier0"),
    ("PIR Query (MB)", "query"),
    ("PIR Response (MB)", "response"),
)


def criterion_mean(estimates: Path) -> Optional[float]:
    """Criterion's latest mean point estimate, in nanoseconds."""
    if not estimates.is_file():
        return None
    try:
        data = json.loads(estimates.read_text(encoding="utf-8"))
        return float(data["mean"]["point_estimate"])
    except (OSError, json.JSONDecodeError, KeyError, TypeError, ValueError) as error:
        raise ValueError(f"could not read Criterion estimate from {estimates}: {error}") from error


def format_ms(value: Optional[float]) -> str:
    """Two significant figures, matching the root script's formatter."""
    if value is None:
        return ""
    if value == 0:
        return "0.0"
    decimal_places = 1 - math.floor(math.log10(abs(value)))
    rounded = round(value, decimal_places)
    return f"{rounded:.{max(0, decimal_places)}f}"


def render_row(label: str, values: list[str]) -> str:
    return f"        {label} & " + " & ".join(values) + r" \\"


def figure(body: str, caption: str, label: str, heights: tuple[int, ...]) -> str:
    columns = " ".join("c" for _ in heights)
    header = " & ".join(str(h) for h in heights)
    return rf"""\begin{{figure}}
    \centering
    \begin{{tabular}}{{l | {columns}}}
        $h$& {header} \\
        \hline
{body}
    \end{{tabular}}
    \caption{{{caption}}}
    \label{{{label}}}
\end{{figure}}"""


def network_costs(heights: tuple[int, ...]) -> dict[int, dict[str, int]]:
    """Scrapes the analytic byte counts out of the Rust test's stdout."""
    env_heights = " ".join(str(h) for h in heights)
    result = subprocess.run(
        ["cargo", "test", "--release", "find_zcash_pir_network_costs", "--", "--nocapture"],
        cwd=CRATE_ROOT,
        check=True,
        capture_output=True,
        text=True,
        env={**__import__("os").environ, "ZCASH_PIR_HEIGHTS": env_heights},
    )
    pattern = re.compile(
        r"height (?P<height>\d+):\s*"
        r"split: (?P<t0>\d+)\+(?P<t1>\d+)\s*"
        r"Tier 0 broadcast: (?P<tier0>\d+) bytes\s*"
        r"PIR query selector: (?P<selector>\d+) bytes\s*"
        r"PIR query packing key: (?P<packing>\d+) bytes\s*"
        r"PIR response: (?P<response>\d+) bytes\s*"
        r"Steady state per query: (?P<steady>\d+) bytes\s*"
        r"Cold start: (?P<cold>\d+) bytes"
    )
    costs: dict[int, dict[str, int]] = {}
    for match in pattern.finditer(result.stdout):
        height = int(match["height"])
        costs[height] = {
            "split": f"{match['t0']}+{match['t1']}",
            "tier0": int(match["tier0"]),
            "query": int(match["selector"]) + int(match["packing"]),
            "response": int(match["response"]),
            "steady": int(match["steady"]),
            "cold": int(match["cold"]),
        }
    missing = [h for h in heights if h not in costs]
    if missing:
        raise ValueError(f"find_zcash_pir_network_costs did not report heights: {missing}")
    return costs


def render_insertion_table(
    criterion_dir: Path, pirsona_dir: Path, heights: tuple[int, ...]
) -> str:
    def stage(group: str, bench: str, divisor: float) -> list[str]:
        values = []
        for height in heights:
            estimate = criterion_mean(
                criterion_dir / group.format(h=height) / bench / "new" / "estimates.json"
            )
            values.append(format_ms(None if estimate is None else estimate / divisor))
        return values

    def flat(group: str, divisor: float) -> list[str]:
        values = []
        for height in heights:
            estimate = criterion_mean(
                criterion_dir / group.format(h=height) / "new" / "estimates.json"
            )
            values.append(format_ms(None if estimate is None else estimate / divisor))
        return values

    def totals() -> list[str]:
        values = []
        for height in heights:
            parts = []
            for _, bench in REBUILD_STAGES:
                parts.append(
                    criterion_mean(
                        criterion_dir
                        / f"zcash pir rebuild height {height}"
                        / bench
                        / "new"
                        / "estimates.json"
                    )
                )
            for bench in ("tier1_encode", "setup"):
                parts.append(
                    criterion_mean(
                        criterion_dir
                        / f"zcash pir ypir height {height}"
                        / bench
                        / "new"
                        / "estimates.json"
                    )
                )
            values.append(
                "" if any(p is None for p in parts) else format_ms(sum(parts) / 1_000_000_000)
            )
        return values

    rows = [
        render_row(label, stage("zcash pir rebuild height {h}", bench, 1_000_000))
        for label, bench in REBUILD_STAGES
    ]
    rows.append(
        render_row("Tier 1 Encode (ms)", stage("zcash pir ypir height {h}", "tier1_encode", 1_000_000))
    )
    rows.append(
        render_row(
            "YPIR Precomputation (s)$^\\dagger$",
            stage("zcash pir ypir height {h}", "setup", 1_000_000_000),
        )
    )
    rows.append("        \\hline")
    rows.append(render_row("Full Rebuild (s)", totals()))
    rows.append(
        render_row(
            "Row-Local Lower Bound (ms)$^\\ddagger$",
            flat("zcash pir row_local_update height {h}", 1_000_000),
        )
    )
    rows.append("        \\hline")
    rows.append("        \\hline")

    pirsona = []
    for height in heights:
        estimate = criterion_mean(
            pirsona_dir / f"database insertion height {height}" / "new" / "estimates.json"
        )
        pirsona.append(format_ms(None if estimate is None else estimate / 1_000_000))
    rows.append(render_row(r"\oursystem Insertion (ms)", pirsona))

    return figure(
        "\n".join(rows),
        "Cost of admitting a single entry. The Zcash nullifier-PIR design treats "
        "each snapshot as immutable, so one insertion re-runs every stage above. "
        "$^\\dagger$ Dominant term, and capacity-driven: it does not shrink on a "
        "sparsely populated tree. $^\\ddagger$ Cost of re-exporting two Tier 1 rows "
        "and re-hashing a single path. This is an aspirational floor rather than "
        "this design's: it presumes both an incremental PIR hint update, which no "
        "implementation in this family provides, and a leaf layout stable under "
        "insertion, which the sorted punctured-range layout is not.",
        "fig:zcash-pir-insertion",
        heights,
    )


def render_latency_table(criterion_dir: Path, cores: int, heights: tuple[int, ...]) -> str:
    def phase(bench: str) -> list[str]:
        values = []
        for height in heights:
            estimate = criterion_mean(
                criterion_dir
                / f"zcash_pir_h_{height}_c_{cores}"
                / bench
                / "new"
                / "estimates.json"
            )
            values.append(format_ms(None if estimate is None else estimate / 1_000_000))
        return values

    rows = [render_row(label, phase(bench)) for label, bench in RETRIEVAL_PHASES]

    totals = []
    for height in heights:
        # Tier 0 search is excluded: the payload is cached across queries.
        parts = [
            criterion_mean(
                criterion_dir
                / f"zcash_pir_h_{height}_c_{cores}"
                / bench
                / "new"
                / "estimates.json"
            )
            for _, bench in RETRIEVAL_PHASES
        ]
        totals.append(
            "" if any(p is None for p in parts) else format_ms(sum(parts) / 1_000_000)
        )
    rows.append("        \\hline")
    rows.append(render_row("Total Latency (ms)", totals))

    return figure(
        "\n".join(rows),
        "Retrieval latency of the Zcash nullifier-PIR architecture. A single "
        "round trip: the row is located by plaintext binary search over Tier 0, "
        "so no keyword-PIR step is needed, and one query returns an entire "
        "subtree block which the client rehashes locally.",
        "fig:zcash-pir-latency",
        heights,
    )


def render_network_table(costs: dict[int, dict[str, int]], heights: tuple[int, ...]) -> str:
    rows = [
        render_row(label, [format_ms(costs[h][field] / 1_000_000) for h in heights])
        for label, field in NETWORK_ROWS
    ]
    rows.append("        \\hline")
    rows.append(
        render_row(
            "Steady State (MB)",
            [format_ms(costs[h]["steady"] / 1_000_000) for h in heights],
        )
    )
    rows.append(
        render_row(
            "Cold Start (MB)",
            [format_ms(costs[h]["cold"] / 1_000_000) for h in heights],
        )
    )
    rows.append("        \\hline")
    rows.append(render_row("Tier Split", [costs[h]["split"] for h in heights]))

    return figure(
        "\n".join(rows),
        "Communication of the Zcash nullifier-PIR architecture. The query is "
        "dominated by the CDKS packing key, which is re-sent on every request "
        "because the scheme keeps no client state between queries; steady-state "
        "cost is therefore almost flat in the tree height. Tier 0 is cacheable "
        "and counted only in cold start.",
        "fig:zcash-pir-network",
        heights,
    )



# ---------------------------------------------------------------------------
# Figures
#
# Rendered with matplotlib through the shared `scripts/plotstyle.py`, so every
# figure in the paper uses the same typeface, palette and weights. Output is
# PDF: vector, and with embedded TrueType so the text stays selectable.
#
# Figures are built from the generated LaTeX tables rather than from Criterion
# directly, so `--figures-from-tables` can redraw them without re-running a
# benchmark.
# ---------------------------------------------------------------------------

sys.path.insert(0, str(REPO_ROOT / "scripts"))
import plotstyle as ps  # noqa: E402  (path must be set first)


# Ordered stages get an ordered ramp; the PIR precomputation gets an accent,
# because the single thing this figure exists to show is that it dominates.
BREAKDOWN_SERIES = (
    ("Punctured ranges", "Punctured Ranges (ms)"),
    ("Leaf commitment", "Leaf Commitment (ms)"),
    ("Tree rebuild", "Tree Rebuild (ms)"),
    ("Tier 0 export", "Tier 0 Export (ms)"),
    ("Tier 1 export", "Tier 1 Export (ms)"),
    ("Tier 1 encode", "Tier 1 Encode (ms)"),
    ("YPIR precomputation", "YPIR Precomputation (s)$^\\dagger$"),
)

# Display names are plain text: these label a figure, not a LaTeX table, so the
# `\oursystem` macro must not leak through into the legend.
COMPARISON_SERIES = (
    ("Zcash nullifier PIR", ps.VERMILLION, "Full Rebuild (s)"),
    ("Pirsona", ps.BLUE, r"\oursystem Insertion (ms)"),
)


def table_rows(table: str, heights: tuple[int, ...]) -> dict[str, list[Optional[float]]]:
    """Parses a rendered table back into floats, so figures can be redrawn
    without re-running benchmarks. Non-numeric cells become None."""
    rows: dict[str, list[Optional[float]]] = {}
    for line in table.splitlines():
        if "&" not in line or line.lstrip().startswith("$h$"):
            continue
        cells = line.strip().removesuffix(r"\\").split("&")
        if len(cells) != len(heights) + 1:
            continue
        values: list[Optional[float]] = []
        for cell in cells[1:]:
            text = cell.strip()
            try:
                values.append(float(text))
            except ValueError:
                values.append(None)
        rows[cells[0].strip()] = values
    return rows


def row_milliseconds(
    rows: dict[str, list[Optional[float]]], label: str
) -> list[Optional[float]]:
    """Row values normalised to milliseconds, using the unit in the label."""
    values = rows.get(label)
    if values is None:
        raise ValueError(f"no row labelled {label!r} in the table")
    scale = 1_000.0 if "(s)" in label else 1.0
    return [None if v is None else v * scale for v in values]


def complete_columns(
    rows: dict[str, list[Optional[float]]],
    labels: tuple[str, ...],
    heights: tuple[int, ...],
) -> list[int]:
    """Column indices where every requested row has a measurement."""
    return [
        i
        for i in range(len(heights))
        if all(row_milliseconds(rows, label)[i] is not None for label in labels)
    ]


def compact_ms(value: float) -> str:
    """Compact magnitude label for a millisecond quantity.

    A full sweep spans milliseconds to nearly an hour, so raw figures like
    "3500000" crowd the plot. The axis carries the unit; these carry the
    magnitude.
    """
    if value >= 1_000_000:
        return f"{value / 1_000_000:.3g}M"
    if value >= 1_000:
        return f"{value / 1_000:.3g}k"
    return format_ms(value)


def format_seconds(value: float) -> str:
    """A duration in the largest unit that keeps it readable."""
    if value < 60:
        return f"{value:.3g} s"
    if value < 3600:
        return f"{value / 60:.3g} min"
    return f"{value / 3600:.3g} h"


def _breakdown_figure(rows, heights, out_dir: Path, formats) -> Optional[Path]:
    """Which stage of a rebuild costs what, as a share of the total.

    Shares rather than absolute seconds: rebuild time grows by roughly 4x every
    two levels, so on an absolute axis every height below the largest collapses
    into a sliver and the composition becomes invisible. The absolute total sits
    above each bar, and the comparison figure carries the magnitude story.
    """
    labels = tuple(label for _, label in BREAKDOWN_SERIES)
    columns = complete_columns(rows, labels, heights)
    if not columns:
        return None

    stage_colours = ps.sequential(len(BREAKDOWN_SERIES) - 1) + [ps.VERMILLION]
    series = [
        (
            name,
            colour,
            [row_milliseconds(rows, label)[i] / 1_000 for i in columns],
        )
        for (name, label), colour in zip(BREAKDOWN_SERIES, stage_colours)
    ]
    totals = [sum(v for _, _, vs in series for v in [vs[k]]) for k in range(len(columns))]

    fig, ax = ps.figure(width="onehalf", aspect=0.5)
    ps.stacked_bars(
        ax,
        [str(heights[i]) for i in columns],
        series,
        total_labels=[format_seconds(t) for t in totals],
        normalize=True,
    )
    ax.set_ylim(top=112)
    ps.finish(
        ax,
        xlabel="Tree height $h$",
        ylabel="Share of rebuild time (%)",
        legend_loc="below",
        legend_cols=3,
        reverse=True,
    )
    return ps.save(fig, out_dir / "zcash_pir_insertion_breakdown", formats)[0]


def _comparison_figure(rows, heights, out_dir: Path, formats) -> Optional[Path]:
    """Log-scale comparison against Pirsona's incremental insert.

    A linear axis is useless here: the two quantities differ by more than three
    orders of magnitude, so the Pirsona bar would be invisible.
    """
    series = []
    for name, colour, label in COMPARISON_SERIES:
        try:
            series.append((name, colour, row_milliseconds(rows, label)))
        except ValueError:
            series.append((name, colour, [None] * len(heights)))

    keep = [i for i in range(len(heights)) if any(vs[i] is not None for _, _, vs in series)]
    if not keep:
        return None

    subset = [(name, colour, [vs[i] for i in keep]) for name, colour, vs in series]
    annotations = [
        ["" if v is None else compact_ms(v) for v in vs] for _, _, vs in subset
    ]

    fig, ax = ps.figure(width="single", aspect=0.72)
    ps.grouped_bars(
        ax,
        [str(heights[i]) for i in keep],
        subset,
        log=True,
        annotations=annotations,
    )
    ps.tidy_log_axis(ax)
    # Headroom for the value labels, which sit above the tallest bar.
    top = max(v for _, _, vs in subset for v in vs if v is not None)
    ax.set_ylim(top=top * 3)
    ps.finish(
        ax,
        xlabel="Tree height $h$",
        ylabel="Time per insertion (ms)",
        legend_loc="above",
    )
    return ps.save(fig, out_dir / "zcash_pir_insertion_comparison", formats)[0]


def write_figures(
    table: str,
    heights: tuple[int, ...],
    out_dir: Path,
    formats: tuple[str, ...] = ("pdf",),
) -> None:
    """Writes the insertion figures from the rendered LaTeX table."""
    rows = table_rows(table, heights)
    written = [
        _breakdown_figure(rows, heights, out_dir, formats),
        _comparison_figure(rows, heights, out_dir, formats),
    ]
    if not any(written):
        print("No complete measurements yet; skipped figures.")
        return
    for path in written:
        if path is not None:
            print(f"Wrote {path}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--criterion-dir",
        type=Path,
        default=CRATE_ROOT / "target/criterion",
        help="this crate's Criterion output",
    )
    parser.add_argument(
        "--pirsona-criterion-dir",
        type=Path,
        default=REPO_ROOT / "target/criterion",
        help="root crate's Criterion output, for the comparison row",
    )
    parser.add_argument(
        "--cores",
        type=int,
        default=None,
        help="thread count embedded in the latency group name; inferred if omitted",
    )
    parser.add_argument(
        "--heights",
        type=int,
        nargs="+",
        default=list(DEFAULT_HEIGHTS),
        help="tree heights to tabulate",
    )
    parser.add_argument("--out-dir", type=Path, default=CRATE_ROOT / "scripts")
    parser.add_argument(
        "--skip-network",
        action="store_true",
        help="do not shell out to the network-cost test",
    )
    parser.add_argument(
        "--figures-from-tables",
        action="store_true",
        help="redraw the SVG figures from existing LaTeX tables, running nothing",
    )
    parser.add_argument(
        "--skip-figures",
        action="store_true",
        help="write the LaTeX tables but no figures",
    )
    parser.add_argument(
        "--png",
        action="store_true",
        help="also write PNG alongside the PDF, for quick eyeballing",
    )
    args = parser.parse_args()

    heights = tuple(args.heights)
    formats = ("pdf", "png") if args.png else ("pdf",)
    cores = args.cores
    if cores is None:
        # The group name embeds rayon's thread count; infer it rather than
        # hardcoding, which is what silently emptied the archived tables.
        pattern = re.compile(r"zcash_pir_h_\d+_c_(\d+)$")
        found = {
            int(m.group(1))
            for path in args.criterion_dir.glob("zcash_pir_h_*_c_*")
            if (m := pattern.match(path.name))
        }
        if len(found) > 1:
            raise SystemExit(f"multiple core counts present {sorted(found)}; pass --cores")
        if not found:
            raise SystemExit("no latency results found; pass --cores or run the benchmarks")
        cores = found.pop()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    insertion_path = args.out_dir / "zcash_pir_insertion.tex"

    if args.figures_from_tables:
        if not insertion_path.is_file():
            raise SystemExit(f"{insertion_path} does not exist; run without --figures-from-tables first")
        write_figures(
            insertion_path.read_text(encoding="utf-8"), heights, args.out_dir, formats
        )
        return

    insertion_path.write_text(
        render_insertion_table(args.criterion_dir, args.pirsona_criterion_dir, heights) + "\n",
        encoding="utf-8",
    )
    print(f"Wrote {insertion_path}")

    latency_path = args.out_dir / "zcash_pir_latency.tex"
    latency_path.write_text(
        render_latency_table(args.criterion_dir, cores, heights) + "\n", encoding="utf-8"
    )
    print(f"Wrote {latency_path}")

    if not args.skip_network:
        network_path = args.out_dir / "zcash_pir_network.tex"
        network_path.write_text(
            render_network_table(network_costs(heights), heights) + "\n", encoding="utf-8"
        )
        print(f"Wrote {network_path}")

    if not args.skip_figures:
        write_figures(
            insertion_path.read_text(encoding="utf-8"), heights, args.out_dir, formats
        )


if __name__ == "__main__":
    main()
