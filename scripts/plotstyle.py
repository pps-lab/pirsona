"""Shared plotting style for the paper's figures.

Every figure in the paper should come out of here, so they read as one set:
same typeface as the body text, same palette, same weights. Import it, build a
figure, save it as PDF.

    import plotstyle as ps

    fig, ax = ps.figure(width="single")
    ps.grouped_bars(ax, ["19", "20"], [("Ours", ps.BLUE, [1.3, 1.4])], log=True)
    ps.finish(ax, xlabel="Tree height $h$", ylabel="Time per insertion (ms)")
    ps.save(fig, out_dir / "insertion")

Design choices worth knowing before you deviate from them:

- **PDF, not SVG or PNG.** Vector output scales to any column width, and
  `pdf.fonttype = 42` embeds real TrueType glyphs, so text stays selectable and
  searchable in the compiled paper rather than being outlined into curves.
- **Okabe-Ito palette.** The de-facto standard for colourblind-safe scientific
  figures: eight hues that stay distinguishable under deuteranopia, protanopia
  and greyscale printing. Do not swap in a rainbow map.
- **Serif type.** Matches LaTeX body text, so figure labels do not read as
  pasted in from somewhere else.
- **No chartjunk.** Top and right spines off, horizontal grid only, no frame
  around the legend. The data should be the darkest thing on the page.
"""

from __future__ import annotations

from pathlib import Path
from typing import Iterable, Optional, Sequence

import matplotlib

matplotlib.use("Agg")  # No display needed; keeps this importable over SSH.

import matplotlib.pyplot as plt
from matplotlib.ticker import LogLocator, NullFormatter

# --------------------------------------------------------------------------
# Palette
# --------------------------------------------------------------------------

# Okabe & Ito (2008), "Color Universal Design".
OKABE_ITO = {
    "black": "#000000",
    "orange": "#E69F00",
    "sky": "#56B4E9",
    "green": "#009E73",
    "yellow": "#F0E442",
    "blue": "#0072B2",
    "vermillion": "#D55E00",
    "purple": "#CC79A7",
    "grey": "#999999",
}

BLUE = OKABE_ITO["blue"]
ORANGE = OKABE_ITO["orange"]
GREEN = OKABE_ITO["green"]
VERMILLION = OKABE_ITO["vermillion"]
PURPLE = OKABE_ITO["purple"]
SKY = OKABE_ITO["sky"]
GREY = OKABE_ITO["grey"]

# Default ordering for categorical series. Yellow is omitted: it is illegible
# on white at small sizes.
CATEGORICAL = [BLUE, VERMILLION, GREEN, ORANGE, PURPLE, SKY, GREY]


def sequential(n: int, base: str = BLUE, light: float = 0.78) -> list[str]:
    """`n` shades of one hue, light to dark.

    Use this for *ordered* series -- pipeline stages, tree levels -- where a
    categorical palette would wrongly imply the categories are unrelated. The
    ramp stops short of white so the lightest band still has an edge.
    """
    if n <= 0:
        return []
    if n == 1:
        return [base]
    r, g, b = (int(base[i : i + 2], 16) / 255 for i in (1, 3, 5))
    shades = []
    for i in range(n):
        # 0 -> lightest, 1 -> the base hue.
        t = i / (n - 1)
        mix = light * (1 - t)
        shades.append(
            "#%02x%02x%02x"
            % tuple(round(255 * (c + (1 - c) * mix)) for c in (r, g, b))
        )
    return shades


# --------------------------------------------------------------------------
# Style
# --------------------------------------------------------------------------

# Ends in DejaVu Serif, which ships with matplotlib, so a machine without
# Times still renders rather than falling back to sans mid-figure.
_SERIF_STACK = ["Times New Roman", "Nimbus Roman", "Charter", "STIXGeneral", "DejaVu Serif"]

_CONTEXTS = {
    # Point sizes assume the figure is placed at its natural width, unscaled.
    "paper": {"base": 9.0, "line": 0.8},
    "slides": {"base": 15.0, "line": 1.3},
}


def use_style(context: str = "paper") -> None:
    """Applies the paper style globally. Called for you by `figure()`."""
    if context not in _CONTEXTS:
        raise ValueError(f"unknown context {context!r}; expected one of {sorted(_CONTEXTS)}")
    base = _CONTEXTS[context]["base"]
    line = _CONTEXTS[context]["line"]

    plt.rcParams.update(
        {
            "font.family": "serif",
            "font.serif": _SERIF_STACK,
            "mathtext.fontset": "stix",
            "font.size": base,
            "axes.titlesize": base + 1,
            "axes.labelsize": base,
            "xtick.labelsize": base - 1,
            "ytick.labelsize": base - 1,
            "legend.fontsize": base - 1,
            # Embed TrueType so the compiled paper keeps selectable text.
            "pdf.fonttype": 42,
            "ps.fonttype": 42,
            "axes.spines.top": False,
            "axes.spines.right": False,
            "axes.linewidth": line,
            "axes.axisbelow": True,
            "axes.grid": True,
            "axes.grid.axis": "y",
            "grid.color": "#cccccc",
            "grid.linewidth": line * 0.6,
            "grid.alpha": 0.6,
            "xtick.direction": "out",
            "ytick.direction": "out",
            "xtick.major.width": line,
            "ytick.major.width": line,
            "xtick.major.size": 3,
            "ytick.major.size": 3,
            "legend.frameon": False,
            "legend.handlelength": 1.2,
            "legend.handletextpad": 0.5,
            "legend.columnspacing": 1.2,
            "legend.borderaxespad": 0.3,
            "lines.linewidth": line * 1.6,
            "patch.linewidth": 0,
            "figure.dpi": 150,
            "savefig.dpi": 300,
            # "standard", not "tight": tight cropping shrinks the canvas to
            # its ink, so a figure built at exactly one column wide comes out
            # narrower and then gets upscaled by \includegraphics, enlarging
            # every label. Constrained layout (see `figure`) packs the content
            # inside the requested canvas instead, so the PDF is exactly the
            # width asked for and goes into the paper at 1:1.
            "savefig.bbox": "standard",
            "savefig.pad_inches": 0.0,
            "savefig.transparent": False,
        }
    )


# Usable text widths in inches. `single` is \columnwidth and `double` is
# \textwidth for the paper's USENIX two-column 10pt layout (241.02pt and
# 505.89pt respectively); include at `width=\columnwidth` for a 1:1 placement.
WIDTHS = {"single": 3.335, "onehalf": 5.0, "double": 7.0}


def figure(
    width: str | float = "single",
    aspect: float = 0.66,
    context: str = "paper",
) -> tuple[plt.Figure, plt.Axes]:
    """A styled figure sized to a column width.

    `aspect` is height / width. The default is a little shorter than golden
    ratio, which suits bar charts.
    """
    use_style(context)
    inches = WIDTHS.get(width, width) if isinstance(width, str) else float(width)
    fig, ax = plt.subplots(figsize=(inches, inches * aspect), layout="constrained")
    return fig, ax


# --------------------------------------------------------------------------
# Bar helpers
# --------------------------------------------------------------------------

Series = tuple[str, str, Sequence[Optional[float]]]  # (label, colour, values)


def _pad_categories(ax, n: int, min_span: float = 3.2) -> None:
    """Keeps bars from stretching across the whole axis when there are few
    categories.

    With one or two categories, autoscaled limits leave each bar occupying most
    of the plot, which reads as a design mistake rather than as data. Widening
    the x range keeps the bars a sensible width until enough categories arrive
    to fill it naturally.
    """
    span = max(n, min_span)
    centre = (n - 1) / 2
    ax.set_xlim(centre - span / 2, centre + span / 2)


def _annotate(ax, x: float, y: float, text: str, pad: float = 2.0) -> None:
    ax.annotate(
        text,
        (x, y),
        textcoords="offset points",
        xytext=(0, pad),
        ha="center",
        va="bottom",
        fontsize=plt.rcParams["font.size"] - 2,
    )


def stacked_bars(
    ax,
    categories: Sequence[str],
    series: Sequence[Series],
    bar_width: float = 0.55,
    total_labels: Optional[Sequence[str]] = None,
    normalize: bool = False,
) -> None:
    """Stacked bars, one stack per category, drawn bottom-up in series order.

    `normalize` scales every stack to 100%, which is what you want when the
    totals span orders of magnitude: on an absolute axis the small categories
    collapse into slivers and the composition -- the thing a stacked bar exists
    to show -- becomes unreadable. Pass the absolute totals as `total_labels`
    so the magnitude is not lost.
    """
    positions = range(len(categories))
    raw_totals = [
        sum(0.0 if v is None else v for _, _, values in series for v in [values[i]])
        for i in range(len(categories))
    ]
    bottoms = [0.0] * len(categories)
    for label, colour, values in series:
        heights = [0.0 if v is None else v for v in values]
        if normalize:
            heights = [
                0.0 if total == 0 else 100.0 * h / total
                for h, total in zip(heights, raw_totals)
            ]
        ax.bar(
            positions,
            heights,
            bar_width,
            bottom=bottoms,
            label=label,
            color=colour,
            edgecolor="white",
            linewidth=0.4,
        )
        bottoms = [b + h for b, h in zip(bottoms, heights)]

    if normalize:
        ax.set_ylim(0, 100)

    if total_labels is not None:
        for x, total, text in zip(positions, bottoms, total_labels):
            if text:
                _annotate(ax, x, total, text)

    ax.set_xticks(list(positions))
    ax.set_xticklabels(categories)
    _pad_categories(ax, len(categories))


def grouped_bars(
    ax,
    categories: Sequence[str],
    series: Sequence[Series],
    log: bool = False,
    annotations: Optional[Sequence[Sequence[str]]] = None,
    group_width: float = 0.78,
) -> None:
    """Grouped bars, one cluster per category.

    On a log axis bars are drawn from the bottom of the visible range rather
    than from zero, which is undefined in log space.
    """
    n = len(series)
    bar_width = group_width / n
    if log:
        ax.set_yscale("log")

    finite = [v for _, _, vs in series for v in vs if v is not None and v > 0]
    if log and finite:
        # One decade below the smallest measurement. A bar sitting just above
        # the axis floor would otherwise be a sliver: zero, the usual baseline,
        # does not exist in log space. Bar *lengths* are therefore not
        # proportional to values -- label them, and say "log scale" in the
        # caption.
        floor = 10 ** (_floor_decade(min(finite)) - 1)
        ax.set_ylim(bottom=floor)
    else:
        floor = 0.0

    for j, (label, colour, values) in enumerate(series):
        offsets = [i - group_width / 2 + bar_width * (j + 0.5) for i in range(len(categories))]
        heights, bottoms, xs = [], [], []
        for x, v in zip(offsets, values):
            if v is None or (log and v <= 0):
                continue
            xs.append(x)
            bottoms.append(floor)
            # Height is measured from the baseline, not from zero: matplotlib
            # draws [bottom, bottom + height], so passing the raw value would
            # overshoot every bar by the baseline. Invisible when values are
            # large, badly wrong when they are close to the floor.
            heights.append(v - floor)
        ax.bar(xs, heights, bar_width * 0.88, bottom=floor, label=label,
               color=colour, edgecolor="none")

        if annotations is not None:
            for x, v, text in zip(offsets, values, annotations[j]):
                if v is not None and text:
                    _annotate(ax, x, v, text)

    ax.set_xticks(list(range(len(categories))))
    ax.set_xticklabels(categories)
    _pad_categories(ax, len(categories))


def _floor_decade(value: float) -> int:
    import math

    return math.floor(math.log10(value))


def tidy_log_axis(ax) -> None:
    """Decade ticks with unlabelled minor ticks, so the log spacing reads."""
    ax.yaxis.set_major_locator(LogLocator(base=10))
    ax.yaxis.set_minor_locator(LogLocator(base=10, subs=tuple(range(2, 10))))
    ax.yaxis.set_minor_formatter(NullFormatter())
    ax.grid(True, axis="y", which="major")
    ax.grid(True, axis="y", which="minor", alpha=0.25, linewidth=0.4)


def finish(
    ax,
    xlabel: Optional[str] = None,
    ylabel: Optional[str] = None,
    title: Optional[str] = None,
    legend: bool = True,
    legend_loc: str = "best",
    legend_cols: int = 1,
    legend_outside: bool = False,
    reverse: bool = False,
) -> None:
    """Applies labels and the legend. Call once, after plotting.

    `legend_loc` also accepts two positions matplotlib does not define:
    `"above"` and `"below"` park the legend outside the axes on those sides,
    which keeps it clear of bar-value labels while leaving the figure width
    unchanged. `legend_outside=True` puts it to the right instead, which does
    widen the saved figure beyond the requested column width.

    `reverse` flips the legend order, so a stacked chart's legend reads
    top-down in the same order its segments stack bottom-up.
    """
    if xlabel:
        ax.set_xlabel(xlabel)
    if ylabel:
        ax.set_ylabel(ylabel)
    if title:
        ax.set_title(title)
    handles, labels = ax.get_legend_handles_labels()
    if legend and handles:
        if legend_outside:
            ax.legend(
                handles[::-1] if reverse else handles,
                labels[::-1] if reverse else labels,
                loc="upper left",
                bbox_to_anchor=(1.02, 1.0),
                ncol=legend_cols,
            )
        elif legend_loc == "below":
            # Below the axes, in columns. Unlike an outside-right legend this
            # keeps the figure's *width* exactly what was asked for, which
            # matters when the target is a fixed column width.
            ax.legend(
                handles[::-1] if reverse else handles,
                labels[::-1] if reverse else labels,
                loc="upper center",
                bbox_to_anchor=(0.5, -0.22),
                ncol=legend_cols if legend_cols > 1 else len(labels),
                borderaxespad=0.0,
            )
        elif legend_loc == "above":
            # Parked above the axes, where it cannot collide with bar-value
            # labels no matter how the data scales.
            ax.legend(
                handles,
                labels,
                loc="lower left",
                bbox_to_anchor=(0.0, 1.01, 1.0, 0.2),
                mode="expand",
                ncol=legend_cols if legend_cols > 1 else len(labels),
                borderaxespad=0.0,
            )
        else:
            ax.legend(loc=legend_loc, ncol=legend_cols)


def save(
    fig,
    stem: Path | str,
    formats: Iterable[str] = ("pdf",),
    close: bool = True,
) -> list[Path]:
    """Writes `stem.<ext>` for each format and returns the paths.

    PDF is the default and the one the paper should include; pass
    `formats=("pdf", "png")` when you want something quick to eyeball.
    """
    stem = Path(stem)
    stem.parent.mkdir(parents=True, exist_ok=True)
    written = []
    for ext in formats:
        path = stem.with_suffix(f".{ext}")
        fig.savefig(path)
        written.append(path)
    if close:
        plt.close(fig)
    return written
