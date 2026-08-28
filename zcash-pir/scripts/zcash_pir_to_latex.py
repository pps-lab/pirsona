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

# Retrieval phases of each system, in protocol order. The two blocks line up
# role by role -- query generation, server evaluation, response extraction --
# except that each Pirsona role appears twice, once per round trip.
#
# Rows marked with a star are excluded from the online total. They are the
# per-client one-off each design pays before its first query and never again:
# Zcash caches the Tier 0 payload, Pirsona reuses its Spiral public parameters
# across logins. Counting either against a steady-state query would flatter the
# other system.
ZCASH_PHASES = (
    ("Tier 0 Search (ms)$^\\ast$", "tier0_search"),
    ("PIR Query (ms)", "ypir_query_gen"),
    ("PIR Eval (ms)", "ypir_server_eval"),
    ("PIR Extract (ms)", "ypir_decode"),
    ("Subtree Rebuild (ms)", "subtree_rebuild"),
)

PIRSONA_PHASES = (
    ("Public Parameters (ms)$^\\ast$", "pub_param_generation"),
    ("KPIR Query (ms)", "kpir_query_generation"),
    ("KPIR Eval (ms)", "kpir_server_evaluation"),
    ("KPIR Extract (ms)", "kpir_response_processing"),
    ("TreePIR Query (ms)", "treepir_query_generation"),
    ("TreePIR Eval (ms)", "treepir_server_evaluation"),
    ("TreePIR Extract (ms)", "treepir_response_processing"),
)

# Benchmarks summed into each system's online total: everything above minus the
# starred amortized row.
ZCASH_ONLINE = tuple(b for _, b in ZCASH_PHASES if b != "tier0_search")
PIRSONA_ONLINE = tuple(b for _, b in PIRSONA_PHASES if b != "pub_param_generation")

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


def format_ms_floor(value: Optional[float]) -> str:
    """As `format_ms`, but collapses anything under 10 us to a bound.

    Two significant figures on a 15 ns binary search renders as "0.000015",
    which reads as a typo next to a 300 ms column and carries no information
    the bound does not.
    """
    if value is not None and 0 < value < 0.01:
        return "$<$0.01"
    return format_ms(value)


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


def render_latency_table(
    criterion_dir: Path,
    pirsona_dir: Path,
    cores: int,
    heights: tuple[int, ...],
) -> str:
    """Retrieval latency of both systems, phase by phase, in one table.

    The two blocks are directly comparable because they end at the same place:
    a verified authentication path in the client's hands. What differs is how
    many round trips it took to get there, which the totals do not show and the
    caption has to.
    """

    def zcash_ms(height: int, bench: str) -> Optional[float]:
        estimate = criterion_mean(
            criterion_dir
            / f"zcash_pir_h_{height}_c_{cores}"
            / bench
            / "new"
            / "estimates.json"
        )
        return None if estimate is None else estimate / 1_000_000

    def pirsona_ms(height: int, bench: str) -> Optional[float]:
        estimate = criterion_mean(
            pirsona_dir
            / f"full_protocol_h_{height}_c_{cores}"
            / bench
            / "new"
            / "estimates.json"
        )
        return None if estimate is None else estimate / 1_000_000

    def block(phases, reader, online: tuple[str, ...], total_label: str) -> list[str]:
        rows = [
            render_row(label, [format_ms_floor(reader(h, bench)) for h in heights])
            for label, bench in phases
        ]
        totals = []
        for height in heights:
            parts = [reader(height, bench) for bench in online]
            totals.append("" if any(p is None for p in parts) else format_ms(sum(parts)))
        rows.append("        \\hline")
        rows.append(render_row(total_label, totals))
        return rows

    if not any(
        (pirsona_dir / f"full_protocol_h_{h}_c_{cores}").is_dir() for h in heights
    ):
        available = sorted(p.name for p in pirsona_dir.glob("full_protocol_h_*_c_*"))
        print(
            f"  warning: no Pirsona latency group at {cores} threads; the "
            f"comparison block will be empty. Present: {available}"
        )

    rows = block(ZCASH_PHASES, zcash_ms, ZCASH_ONLINE, "Zcash Online Total (ms)")
    rows.append("        \\hline")
    rows.append("        \\hline")
    rows.extend(
        block(
            PIRSONA_PHASES,
            pirsona_ms,
            PIRSONA_ONLINE,
            r"\oursystem Online Total (ms)",
        )
    )

    return figure(
        "\n".join(rows),
        "Retrieval latency, both systems on the same machine. Each block ends "
        "with a verified authentication path at the client. Zcash needs a "
        "single round trip: the row is located by plaintext binary search over "
        "Tier 0, so there is no keyword-PIR step, and one query returns a whole "
        "subtree block, which the client then rehashes locally. \\oursystem "
        "needs two strictly sequential round trips, because the TreePIR query "
        "index is whatever the keyword-PIR response returns; its totals "
        "therefore understate wall-clock latency by one extra network "
        "round trip. $^\\ast$ Per-client one-off, excluded from the online "
        "total: the Tier 0 payload is cached across queries, and \\oursystem's "
        "Spiral public parameters are reused across logins.",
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


# The head-to-head latency figure. Same colours as the insertion comparison --
# Zcash vermillion, Pirsona blue -- so a reader who has seen one figure reads
# the other without consulting the legend again.
LATENCY_SERIES = (
    ("Zcash nullifier PIR", ps.VERMILLION, "Zcash Online Total (ms)"),
    ("Pirsona", ps.BLUE, r"\oursystem Online Total (ms)"),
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


def compact_duration(milliseconds: float) -> str:
    """A latency with its unit, in whichever of ms or s reads better.

    "1.79k ms" is not a unit anyone writes; past a second, say seconds.
    """
    if milliseconds >= 1000:
        return f"{milliseconds / 1000:.3g} s"
    return f"{milliseconds:.3g} ms"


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

    A linear axis is useless here: the two quantities differ by up to 64,000x,
    so the Pirsona bars come out sub-pixel and are not drawn at all.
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


# The same four roles on both sides of the protocol, so the stacks compare.
# Each Pirsona role is the sum of its keyword-PIR and TreePIR halves, because
# it performs every role twice -- once per round trip. Client post-processing
# exists only on the Zcash side: rebuilding the subtree out of the fetched
# block is the work it does instead of a second round trip.
LATENCY_ROLES = (
    ("Query generation", ("PIR Query (ms)",), ("KPIR Query (ms)", "TreePIR Query (ms)")),
    ("Server evaluation", ("PIR Eval (ms)",), ("KPIR Eval (ms)", "TreePIR Eval (ms)")),
    (
        "Response extraction",
        ("PIR Extract (ms)",),
        ("KPIR Extract (ms)", "TreePIR Extract (ms)"),
    ),
    ("Client post-processing", ("Subtree Rebuild (ms)",), ()),
)


def _role_breakdown_figure(rows, heights, out_dir: Path, formats) -> Optional[Path]:
    """Where each system's latency goes, role by role.

    The totals figure says Zcash is faster; this says why. Both systems are
    broken into the same four roles, so the comparison is like for like -- and
    the one row that exists on only one side, client post-processing, is the
    price Zcash pays for needing a single round trip.
    """

    def total(labels, index) -> Optional[float]:
        values = []
        for label in labels:
            try:
                values.append(row_milliseconds(rows, label)[index])
            except ValueError:
                return None
        if any(v is None for v in values):
            return None
        return sum(values)

    keep = [
        i
        for i in range(len(heights))
        if all(
            total(zc, i) is not None and (not pr or total(pr, i) is not None)
            for _, zc, pr in LATENCY_ROLES
        )
    ]
    if not keep:
        return None

    # Segment shares come from the per-phase rows, but the printed total comes
    # from the table's own total row. Those rows are rounded to two significant
    # figures before this function sees them, so re-adding the segments drifts
    # from the table by a percent or so -- and a figure that disagrees with the
    # table printed beside it costs more trust than the drift is worth.
    def stated_total(label: str, index: int) -> Optional[float]:
        try:
            return row_milliseconds(rows, label)[index]
        except ValueError:
            return None

    categories, columns, stated = [], [], []
    for i in keep:
        categories.append(f"{heights[i]}\nZcash")
        columns.append([total(zc, i) or 0.0 for _, zc, _ in LATENCY_ROLES])
        stated.append(stated_total(LATENCY_SERIES[0][2], i))
        categories.append(f"{heights[i]}\nPirsona")
        columns.append([(total(pr, i) or 0.0) if pr else 0.0 for _, _, pr in LATENCY_ROLES])
        stated.append(stated_total(LATENCY_SERIES[1][2], i))

    shades = ps.sequential(len(LATENCY_ROLES))
    series = [
        (name, shades[k], [col[k] for col in columns])
        for k, (name, _, _) in enumerate(LATENCY_ROLES)
    ]
    totals = [
        summed if quoted is None else quoted
        for summed, quoted in zip((sum(col) for col in columns), stated)
    ]

    # Shares, not milliseconds. Server evaluation is 65-99% of every bar, so on
    # an absolute axis the other three roles are invisible slivers and the
    # figure degenerates into a redundant copy of the totals plot. The absolute
    # total sits above each bar; the composition is what this one is for.
    fig, ax = ps.figure(width="onehalf", aspect=0.5)
    ps.stacked_bars(
        ax,
        categories,
        series,
        total_labels=[compact_duration(t) for t in totals],
        normalize=True,
    )
    ax.set_ylim(top=112)
    ps.finish(
        ax,
        ylabel="Share of retrieval latency (%)",
        legend_loc="below",
        legend_cols=4,
        reverse=True,
    )
    return ps.save(fig, out_dir / "zcash_pir_latency_breakdown", formats)[0]


def _latency_figure(rows, heights, out_dir: Path, formats) -> Optional[Path]:
    """Online retrieval latency of both systems against tree height.

    Deliberately a linear axis, unlike the insertion comparison. There the two
    quantities differ by three orders of magnitude and a linear axis hides one
    of them; here they differ by about 4x and the point of the figure is that
    the gap *widens* with height. A log axis would render that widening as two
    near-parallel lines and throw away the finding.
    """
    series = []
    for name, colour, label in LATENCY_SERIES:
        try:
            series.append((name, colour, row_milliseconds(rows, label)))
        except ValueError:
            series.append((name, colour, [None] * len(heights)))

    keep = [i for i in range(len(heights)) if all(vs[i] is not None for _, _, vs in series)]
    if not keep:
        return None

    subset = [(name, colour, [vs[i] for i in keep]) for name, colour, vs in series]
    annotations = [[compact_ms(v) for v in vs] for _, _, vs in subset]

    fig, ax = ps.figure(width="single", aspect=0.72)
    ps.grouped_bars(
        ax,
        [str(heights[i]) for i in keep],
        subset,
        annotations=annotations,
    )
    top = max(v for _, _, vs in subset for v in vs)
    ax.set_ylim(top=top * 1.22)  # Headroom for the value labels.
    ps.finish(
        ax,
        xlabel="Tree height $h$",
        ylabel="Online retrieval latency (ms)",
        legend_loc="above",
    )
    return ps.save(fig, out_dir / "zcash_pir_latency_comparison", formats)[0]


def write_latency_figure(
    table: str,
    heights: tuple[int, ...],
    out_dir: Path,
    formats: tuple[str, ...] = ("pdf",),
) -> None:
    """Writes the latency figures from the rendered LaTeX table."""
    rows = table_rows(table, heights)
    written = [
        _latency_figure(rows, heights, out_dir, formats),
        _role_breakdown_figure(rows, heights, out_dir, formats),
    ]
    if not any(written):
        print("No height has both systems measured yet; skipped the latency figures.")
    for path in written:
        if path is not None:
            print(f"Wrote {path}")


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
    parser.add_argument(
        "--insertion-heights",
        type=int,
        nargs="+",
        default=None,
        help=(
            "heights for the insertion table and its figures; defaults to "
            "--heights. Split them when the two results were measured over "
            "different sweeps -- a height with latency but no rebuild data "
            "would otherwise enter the comparison figure as a lone Pirsona "
            "bar, which reads as Zcash having no insertion cost there"
        ),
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
    insertion_heights = tuple(args.insertion_heights or args.heights)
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
    latency_path = args.out_dir / "zcash_pir_latency.tex"

    if args.figures_from_tables:
        if not insertion_path.is_file():
            raise SystemExit(f"{insertion_path} does not exist; run without --figures-from-tables first")
        write_figures(
            insertion_path.read_text(encoding="utf-8"),
            insertion_heights,
            args.out_dir,
            formats,
        )
        if latency_path.is_file():
            write_latency_figure(
                latency_path.read_text(encoding="utf-8"), heights, args.out_dir, formats
            )
        return

    insertion_path.write_text(
        render_insertion_table(
            args.criterion_dir, args.pirsona_criterion_dir, insertion_heights
        )
        + "\n",
        encoding="utf-8",
    )
    print(f"Wrote {insertion_path}")

    latency_path.write_text(
        render_latency_table(
            args.criterion_dir, args.pirsona_criterion_dir, cores, heights
        )
        + "\n",
        encoding="utf-8",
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
            insertion_path.read_text(encoding="utf-8"),
            insertion_heights,
            args.out_dir,
            formats,
        )
        write_latency_figure(
            latency_path.read_text(encoding="utf-8"), heights, args.out_dir, formats
        )


if __name__ == "__main__":
    main()
