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
from html import escape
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
        "sparsely populated tree. $^\\ddagger$ Lower bound if only the rows an "
        "insertion touches were rebuilt; excludes any PIR hint update, which no "
        "implementation in this family provides.",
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
# SVG is emitted by hand, as in `scripts/full_protocol_to_latex.py`: the repo
# has no plotting dependency and the Python side is stdlib-only. Figures are
# rendered from the generated LaTeX tables, so `--figures-from-tables` can
# redraw them without re-running any benchmark.
# ---------------------------------------------------------------------------

# Blues for the tree work, greens for the export, red for the PIR
# precomputation that dominates -- the same family convention the root script
# uses. Legend labels are kept short so the 2x-font variant still fits.
BREAKDOWN_SERIES = (
    ("Ranges", "Punctured Ranges (ms)", "#9ecae1"),
    ("Leaves", "Leaf Commitment (ms)", "#4292c6"),
    ("Tree", "Tree Rebuild (ms)", "#08519c"),
    ("Tier 0", "Tier 0 Export (ms)", "#a1d99b"),
    ("Tier 1", "Tier 1 Export (ms)", "#41ab5d"),
    ("Encode", "Tier 1 Encode (ms)", "#006d2c"),
    ("YPIR Setup", "YPIR Precomputation (s)$^\\dagger$", "#cb181d"),
)

# Display names are plain text: these label an SVG, not a LaTeX table, so the
# `\oursystem` macro must not leak through into the figure legend.
COMPARISON_SERIES = (
    ("Zcash rebuild", "Full Rebuild (s)", "#cb181d"),
    ("Zcash row-local", "Row-Local Lower Bound (ms)$^\\ddagger$", "#fb6a4a"),
    ("Pirsona insert", r"\oursystem Insertion (ms)", "#4292c6"),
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


def nice_interval(span: float) -> float:
    """A round tick interval giving roughly four to eight major ticks."""
    if span <= 0:
        return 1.0
    rough = span / 5
    magnitude = 10 ** math.floor(math.log10(rough))
    for step in (1, 2, 2.5, 5, 10):
        if rough <= step * magnitude:
            return step * magnitude
    return 10 * magnitude


def _axis_frame(n_bars: int, slot: float, legend_width: int, fs: float) -> tuple:
    """Canvas geometry that adapts to the number of columns and the font scale.

    The plotting area stays a fixed size; only the margins that hold text grow
    with `fs`. That is what makes the 2x variant a genuine presentation
    variant -- larger text relative to the plot -- rather than a uniform zoom.
    Adapting to `n_bars` keeps a partial sweep from rendering as one bar adrift
    in a wide empty axis.
    """
    left = int(95 * fs)
    top = int(55 * fs)
    plot_width = int(max(260, min(650, slot * n_bars)))
    plot_height = 430
    width = left + plot_width + int(legend_width * fs)
    height = top + plot_height + int(95 * fs)
    return left, top, plot_width, plot_height, width, height


def _svg_header(width: int, height: int, title: str, fs: float) -> list[str]:
    return [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
        '<rect width="100%" height="100%" fill="white"/>',
        f'<text x="{width / 2}" y="{28 * fs:.0f}" text-anchor="middle" font-family="sans-serif" font-size="{20 * fs:g}">{escape(title)}</text>',
    ]


def _x_axis_labels(svg, heights, xs, bottom, left, plot_width, fs) -> None:
    for x, benchmark_height in zip(xs, heights):
        svg.append(
            f'<text x="{x:.2f}" y="{bottom + 23 * fs:.2f}" text-anchor="middle" font-family="sans-serif" font-size="{14 * fs:g}">{benchmark_height}</text>'
        )
    svg.append(
        f'<text x="{left + plot_width / 2}" y="{bottom + 58 * fs:.2f}" text-anchor="middle" font-family="sans-serif" font-size="{15 * fs:g}">Tree height h</text>'
    )


def _y_axis_label(svg, label, left, top, plot_height, fs) -> None:
    x = 24 * fs
    y = top + plot_height / 2
    svg.append(
        f'<text x="{x:.0f}" y="{y}" text-anchor="middle" font-family="sans-serif" font-size="{15 * fs:g}" transform="rotate(-90 {x:.0f} {y})">{escape(label)}</text>'
    )


def _legend(svg, entries, legend_x, legend_y, fs) -> None:
    swatch = 18 * fs
    spacing = 31 * fs
    for i, (label, color) in enumerate(entries):
        y = legend_y + i * spacing
        svg.append(
            f'<rect x="{legend_x:.0f}" y="{y:.0f}" width="{swatch:.0f}" height="{swatch:.0f}" fill="{color}"/>'
        )
        svg.append(
            f'<text x="{legend_x + swatch + 9 * fs:.0f}" y="{y + 14 * fs:.0f}" font-family="sans-serif" font-size="{13 * fs:g}">{escape(label)}</text>'
        )


def render_stacked_bar_svg(
    components: list[tuple[str, str, list[float]]],
    y_axis_label: str,
    title: str,
    heights: tuple[int, ...],
    fs: float = 1.0,
) -> str:
    """Stacked bars on a linear axis, one column per tree height."""
    left, top, plot_width, plot_height, width, height = _axis_frame(
        len(heights), 130, 205, fs
    )
    bottom = top + plot_height
    max_total = max(
        (sum(component[2][i] for component in components) for i in range(len(heights))),
        default=0.0,
    )
    tick_interval = nice_interval(max_total)
    y_max = max(tick_interval, math.ceil(max_total / tick_interval) * tick_interval)
    gap = plot_width / len(heights)
    bar_width = min(96.0, gap * 0.5)

    svg = _svg_header(width, height, title, fs)

    minor_interval = tick_interval / 5
    for minor_tick in range(int(round(y_max / minor_interval)) + 1):
        value = minor_tick * minor_interval
        y = bottom - plot_height * value / y_max
        is_major = minor_tick % 5 == 0
        svg.append(
            f'<line x1="{left - (6 if is_major else 3)}" y1="{y:.2f}" x2="{left + plot_width}" y2="{y:.2f}" stroke="{"#dddddd" if is_major else "#eeeeee"}"/>'
        )
        if is_major:
            svg.append(
                f'<text x="{left - 10}" y="{y + 5 * fs:.2f}" text-anchor="end" font-family="sans-serif" font-size="{13 * fs:g}">{escape(format_ms(value))}</text>'
            )

    svg.extend(
        [
            f'<line x1="{left}" y1="{top}" x2="{left}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
            f'<line x1="{left}" y1="{bottom}" x2="{left + plot_width}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
        ]
    )

    centres = []
    for i in range(len(heights)):
        centre = left + gap * (i + 0.5)
        centres.append(centre)
        x = centre - bar_width / 2
        stacked = 0.0
        for _, color, values in components:
            value = values[i]
            if value:
                segment = plot_height * value / y_max
                y = bottom - plot_height * (stacked + value) / y_max
                svg.append(
                    f'<rect x="{x:.2f}" y="{y:.2f}" width="{bar_width:.2f}" height="{segment:.2f}" fill="{color}" stroke="white" stroke-width="0.5"/>'
                )
            stacked += value
        total_y = bottom - plot_height * stacked / y_max
        svg.append(
            f'<text x="{centre:.2f}" y="{total_y - 8:.2f}" text-anchor="middle" font-family="sans-serif" font-size="{13 * fs:g}">{escape(format_ms(stacked))}</text>'
        )

    _x_axis_labels(svg, heights, centres, bottom, left, plot_width, fs)
    _y_axis_label(svg, y_axis_label, left, top, plot_height, fs)
    _legend(
        svg,
        [(label, color) for label, color, _ in components],
        left + plot_width + 35 * fs,
        top + 15 * fs,
        fs,
    )
    svg.append("</svg>")
    return "\n".join(svg)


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


def _log_tick_label(exponent: int) -> str:
    value = 10.0 ** exponent
    if value >= 1_000_000:
        return f"{value / 1_000_000:g}M"
    if value >= 1_000:
        return f"{value / 1_000:g}k"
    return f"{value:g}"


def render_grouped_log_bar_svg(
    series: list[tuple[str, str, list[Optional[float]]]],
    y_axis_label: str,
    title: str,
    heights: tuple[int, ...],
    fs: float = 1.0,
) -> str:
    """Grouped bars on a base-10 log axis.

    A linear axis is useless here: the quantities span roughly four orders of
    magnitude, so the smaller bars would be invisible. Each bar carries its
    value, which is what makes the ratio readable.
    """
    n_series = len(series)
    left, top, plot_width, plot_height, width, height = _axis_frame(
        len(heights), 170, 215, fs
    )
    bottom = top + plot_height

    values = [v for _, _, vs in series for v in vs if v is not None and v > 0]
    if not values:
        raise ValueError("no positive values to plot")
    min_exp = math.floor(math.log10(min(values)))
    max_exp = math.ceil(math.log10(max(values)))
    if max_exp == min_exp:
        max_exp += 1
    decades = max_exp - min_exp

    def y_of(value: float) -> float:
        return bottom - plot_height * (math.log10(value) - min_exp) / decades

    svg = _svg_header(width, height, title, fs)

    for exponent in range(min_exp, max_exp + 1):
        y = y_of(10.0 ** exponent)
        svg.append(
            f'<line x1="{left - 6}" y1="{y:.2f}" x2="{left + plot_width}" y2="{y:.2f}" stroke="#dddddd"/>'
        )
        svg.append(
            f'<text x="{left - 10}" y="{y + 5 * fs:.2f}" text-anchor="end" font-family="sans-serif" font-size="{13 * fs:g}">{escape(_log_tick_label(exponent))}</text>'
        )
        # Minor ticks at 2..9 within the decade, so the log spacing reads.
        for minor in range(2, 10):
            value = minor * 10.0 ** exponent
            if math.log10(value) > max_exp:
                break
            ym = y_of(value)
            svg.append(
                f'<line x1="{left}" y1="{ym:.2f}" x2="{left + plot_width}" y2="{ym:.2f}" stroke="#f2f2f2"/>'
            )

    svg.extend(
        [
            f'<line x1="{left}" y1="{top}" x2="{left}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
            f'<line x1="{left}" y1="{bottom}" x2="{left + plot_width}" y2="{bottom}" stroke="black" stroke-width="1.5"/>',
        ]
    )

    gap = plot_width / len(heights)
    bar_width = min(46.0, gap / (n_series + 1.2))
    centres = []
    for i in range(len(heights)):
        centre = left + gap * (i + 0.5)
        centres.append(centre)
        group_width = bar_width * n_series
        for j in range(n_series):
            value = series[j][2][i]
            if value is None or value <= 0:
                continue
            x = centre - group_width / 2 + j * bar_width
            y = y_of(value)
            svg.append(
                f'<rect x="{x:.2f}" y="{y:.2f}" width="{bar_width - 3:.2f}" height="{bottom - y:.2f}" fill="{_series_color(series, j)}" stroke="white" stroke-width="0.5"/>'
            )
            svg.append(
                f'<text x="{x + (bar_width - 3) / 2:.2f}" y="{y - 6:.2f}" text-anchor="middle" font-family="sans-serif" font-size="{12 * fs:g}">{escape(compact_ms(value))}</text>'
            )

    _x_axis_labels(svg, heights, centres, bottom, left, plot_width, fs)
    _y_axis_label(svg, y_axis_label, left, top, plot_height, fs)
    _legend(
        svg,
        [(label, _series_color(series, j)) for j, (label, _, _) in enumerate(series)],
        left + plot_width + 35 * fs,
        top + 15 * fs,
        fs,
    )
    svg.append("</svg>")
    return "\n".join(svg)


def _series_color(series, index: int) -> str:
    return series[index][1]


def render_insertion_figures(
    table: str, heights: tuple[int, ...], fs: float = 1.0
) -> dict[str, str]:
    """Both insertion figures, drawn from the rendered LaTeX table."""
    rows = table_rows(table, heights)
    figures: dict[str, str] = {}

    # Stacked breakdown, in seconds, over the heights that have a full set of
    # stage measurements.
    stage_labels = tuple(label for _, label, _ in BREAKDOWN_SERIES)
    columns = complete_columns(rows, stage_labels, heights)
    if columns:
        subset = tuple(heights[i] for i in columns)
        components = [
            (
                name,
                color,
                [row_milliseconds(rows, label)[i] / 1_000 for i in columns],
            )
            for name, label, color in BREAKDOWN_SERIES
        ]
        figures["zcash_pir_insertion_breakdown"] = render_stacked_bar_svg(
            components,
            "Rebuild time (s)",
            "Cost of one insertion, by stage",
            subset,
            fs,
        )

    # Log-scale comparison. Columns are kept if any series has a value, so the
    # Zcash bars still render before the Pirsona baseline has been run.
    comparison = []
    for name, label, color in COMPARISON_SERIES:
        try:
            comparison.append((name, color, row_milliseconds(rows, label)))
        except ValueError:
            comparison.append((name, color, [None] * len(heights)))
    keep = [
        i
        for i in range(len(heights))
        if any(vs[i] is not None for _, _, vs in comparison)
    ]
    if keep:
        subset = tuple(heights[i] for i in keep)
        series = [(name, color, [vs[i] for i in keep]) for name, color, vs in comparison]
        figures["zcash_pir_insertion_comparison"] = render_grouped_log_bar_svg(
            series,
            "Time per insertion (ms, log scale)",
            "Insertion cost: Zcash PIR vs Pirsona",
            subset,
            fs,
        )

    return figures


def write_figures(table: str, heights: tuple[int, ...], out_dir: Path) -> None:
    """Writes each figure and its 2x-font presentation variant.

    Both scales are rendered natively rather than by rescaling the finished
    SVG, so the larger text gets margins sized for it instead of overflowing.
    """
    figures = render_insertion_figures(table, heights)
    if not figures:
        print("No complete measurements yet; skipped figures.")
        return
    large = render_insertion_figures(table, heights, fs=2.0)
    for name, svg in figures.items():
        path = out_dir / f"{name}.svg"
        path.write_text(svg + "\n", encoding="utf-8")
        print(f"Wrote {path}")

        large_path = out_dir / f"{name}_2x_font.svg"
        large_path.write_text(large[name] + "\n", encoding="utf-8")
        print(f"Wrote {large_path}")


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
        help="write the LaTeX tables but no SVG figures",
    )
    args = parser.parse_args()

    heights = tuple(args.heights)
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
        write_figures(insertion_path.read_text(encoding="utf-8"), heights, args.out_dir)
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
        write_figures(insertion_path.read_text(encoding="utf-8"), heights, args.out_dir)


if __name__ == "__main__":
    main()
